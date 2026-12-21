"""嚴格唯讀 Shioaji 1.8.1 同步與行情查詢服務（支援離線降級、節流、配額監控與背景 SSE 同步）。"""

from __future__ import annotations

import asyncio
import contextlib
import datetime as dt
import logging
import os
import sqlite3
import threading
import time
import uuid
from collections import Counter
from dataclasses import asdict, dataclass, field
from typing import TYPE_CHECKING, Any

import duckdb
import shioaji as sj

from dahow_backend.config import (
    DEFAULT_USAGE_LIMIT_MB,
    USAGE_WARNING_RATIO,
    has_shioaji_credentials,
    is_tw_trading_limits_window,
    sanitize_error_message,
    taipei_now,
    taipei_today,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Generator, Sequence

    from dahow_backend.storage import (
        ContractCatalogRow,
        ContractRow,
        CreditEnquireRow,
        DailyQuoteRow,
        IndexComponentRow,
        IndexIndustryGroupRow,
        KBarRow,
        MarketSnapshotRow,
        NoticeRow,
        PositionDetailRow,
        PositionRow,
        ProfitLossDetailRow,
        ProfitLossRow,
        ProfitLossSummaryRow,
        PunishRow,
        ScannerSnapshotRow,
        SettlementRow,
        ShortStockSourceRow,
        Storage,
        TradingLimitsRow,
    )

SHIOAJI_VERSION: str = str(getattr(sj, "__version__", "1.8.1"))

# 節流與配額常數（符合永豐金合理使用規範）
API_THROTTLE_SEC = 0.25
SNAPSHOT_BATCH_SIZE = 200
INTRADAY_TICKS_DAILY_LIMIT = 10
INTRADAY_KBARS_DAILY_LIMIT = 270
COMPACT_DATE_LEN = 8
DEFAULT_SYNC_LOOKBACK_DAYS = 90

logger = logging.getLogger(__name__)


class SyncCancelledError(Exception):
    """使用者主動中止同步作業。"""


class ReadOnlyServiceError(RuntimeError):
    """唯讀 Shioaji 服務設定、配額或連線錯誤。"""

    def __init__(self, code: str, message: str, *, status_code: int = 400) -> None:
        """建立附帶錯誤代碼與 HTTP 狀態碼之服務錯誤。"""
        super().__init__(sanitize_error_message(message))
        self.code = code
        self.status_code = status_code

    @classmethod
    def missing_credentials(cls) -> ReadOnlyServiceError:
        """缺少 API 金鑰環境變數。"""
        return cls(
            "MISSING_CREDENTIALS",
            "目前為離線模式（未偵測到 SJ_API_KEY / SJ_SEC_KEY，請透過 uv run --env-file 載入）。",
            status_code=503,
        )

    @classmethod
    def unsigned_account(cls) -> ReadOnlyServiceError:
        """證券帳號尚未完成正式環境簽署。"""
        return cls(
            "UNSIGNED_ACCOUNT",
            "證券帳號尚未通過正式環境審核（signed=False），無法查詢正式帳務。",
            status_code=403,
        )

    @classmethod
    def rate_limit_exceeded(cls, kind: str, limit: int) -> ReadOnlyServiceError:
        """超過本機盤中每日查詢保護上限。"""
        return cls(
            "INTRADAY_LIMIT_REACHED",
            f"為避免觸發永豐金盤中限流，今日 {kind} 查詢已達安全上限（{limit} 次）。",
            status_code=429,
        )

    @classmethod
    def quota_guard_triggered(cls, used_mb: float, limit_mb: float) -> ReadOnlyServiceError:
        """超過 80% 每日流量警示閾值，阻擋非必要大型查詢。"""
        return cls(
            "QUOTA_GUARD_TRIGGERED",
            f"今日 API 流量已達 {used_mb:.1f} MB / {limit_mb:.0f} MB（≥80% 保護閾值），已暫停大型行情查詢。",
            status_code=429,
        )


@dataclass(frozen=True)
class SyncRequestParams:
    """增量同步作業參數。"""

    begin_date: str = ""
    end_date: str = ""
    fetch_details: bool = True
    force: bool = False
    scopes: tuple[str, ...] = ("realized", "positions", "summary", "trading_limits", "regulatory", "index")


@dataclass(frozen=True)
class TicksFetchParams:
    """單日逐筆 Ticks 查詢參數。"""

    code: str
    region: str = "TW"
    date: str = ""
    last_cnt: int | None = None
    time_start: str = ""
    time_end: str = ""


@dataclass(frozen=True)
class ScannerFetchParams:
    """排行榜抓取參數。"""

    scanner_type: str = "AmountRank"
    date: str = ""
    count: int = 50
    descending: bool = True


@dataclass
class SyncReport:
    """單次背景增量同步作業之統計報告。"""

    chunks_requested: int = 0
    chunks_skipped_cache: bool = False
    profit_loss_synced: int = 0
    details_fetched: int = 0
    details_skipped_cache: int = 0
    summaries_synced: int = 0
    positions_synced: int = 0
    settlements_synced: int = 0
    trading_limits_synced: bool = False
    punish_synced: int = 0
    notice_synced: int = 0
    index_components_synced: int = 0
    daily_quotes_synced: int = 0
    scanners_synced: int = 0
    credit_synced: int = 0
    snapshots_synced: int = 0
    contracts_resolved: int = 0
    api_calls: int = 0
    cancelled: bool = False
    usage_mb: float | None = None
    usage_limit_mb: float | None = None
    warnings: list[str] = field(default_factory=list)


@dataclass
class SyncJobState:
    """背景同步任務即時狀態。"""

    job_id: str
    status: str = "pending"
    message: str = "等待啟動…"
    fraction: float | None = 0.0
    started_at: str = ""
    finished_at: str = ""
    report: dict[str, Any] | None = None
    error: str | None = None


@dataclass
class _SyncRunContext:
    """單次同步執行期間共用上下文。"""

    api: sj.Shioaji
    acc: sj.Account | None
    begin_date: str
    end_date: str
    fetch_details: bool
    force: bool
    report: SyncReport
    all_codes: set[str]
    cancel_event: threading.Event
    emit: Callable[[str, float | None], None]


def _enum_str(v: object) -> str:
    return str(getattr(v, "value", v) or "")


def _date_str(v: object) -> str:
    if isinstance(v, (dt.date, dt.datetime)):
        return v.isoformat()[:10]
    s = str(v or "").strip()
    if len(s) == COMPACT_DATE_LEN and s.isdigit():
        return f"{s[:4]}-{s[4:6]}-{s[6:8]}"
    return s[:10]


def _opt_float(v: object) -> float | None:
    if v is None:
        return None
    if isinstance(v, (int, float)):
        return float(v)
    if isinstance(v, str):
        try:
            return float(v)
        except ValueError:
            return None
    return None


def _opt_int(v: object) -> int | None:
    if v is None:
        return None
    if isinstance(v, bool):
        return int(v)
    if isinstance(v, (int, float)):
        return int(v)
    if isinstance(v, str):
        try:
            return int(v)
        except ValueError:
            return None
    return None


def _parse_region(region: str) -> sj.Region:
    mapping: dict[str, sj.Region] = {
        "TW": sj.Region.TW,
        "US": sj.Region.US,
        "HK": sj.Region.HK,
        "JP": sj.Region.JP,
    }
    return mapping.get(region.strip().upper(), sj.Region.TW)


def _parse_security_type(sec_type: str) -> sj.SecurityType:
    mapping: dict[str, sj.SecurityType] = {
        "STK": sj.SecurityType.Stock,
        "STOCK": sj.SecurityType.Stock,
        "IND": sj.SecurityType.Index,
        "INDEX": sj.SecurityType.Index,
        "FUT": sj.SecurityType.Future,
        "OPT": sj.SecurityType.Option,
    }
    return mapping.get(sec_type.strip().upper(), sj.SecurityType.Stock)


def _parse_scanner_type(name: str) -> sj.ScannerType:
    mapping: dict[str, sj.ScannerType] = {
        "ChangePercentRank": sj.ScannerType.ChangePercentRank,
        "ChangePriceRank": sj.ScannerType.ChangePriceRank,
        "DayRangeRank": sj.ScannerType.DayRangeRank,
        "VolumeRank": sj.ScannerType.VolumeRank,
        "AmountRank": sj.ScannerType.AmountRank,
        "TickCountRank": sj.ScannerType.TickCountRank,
    }
    return mapping.get(name, sj.ScannerType.AmountRank)


def _contract_info_to_catalog_row(
    region: str,
    security_type: str,
    code: str,
    info: object,
) -> ContractCatalogRow:
    """將 Shioaji StockInfo / UsStockInfo / IndexInfo 轉為統一 ContractCatalogRow。"""
    return {
        "region": region.upper(),
        "security_type": security_type.upper(),
        "code": code.upper(),
        "exchange": _enum_str(getattr(info, "exchange", "")),
        "name": str(getattr(info, "name", "") or code),
        "category": str(getattr(info, "category", "") or ""),
        "currency": _enum_str(getattr(info, "currency", "TWD" if region.upper() == "TW" else "USD")),
        "reference": _opt_float(getattr(info, "reference", None)),
        "limit_up": _opt_float(getattr(info, "limit_up", None)),
        "limit_down": _opt_float(getattr(info, "limit_down", None)),
        "day_trade": _enum_str(getattr(info, "day_trade", "")),
        "margin_loan_ratio": _opt_float(getattr(info, "margin_loan_ratio", None)),
        "short_margin_ratio": _opt_float(getattr(info, "short_margin_ratio", None)),
        "margin_shortable": 1 if getattr(info, "margin_shortable", False) else 0,
        "sbl_shortable": 1 if getattr(info, "sbl_shortable", False) else 0,
        "disposition_level": _opt_int(getattr(info, "disposition_level", 0)) or 0,
        "attention_flag": 1 if getattr(info, "attention_flag", False) else 0,
        "etf_constituent": 1 if getattr(info, "etf_constituent", False) else 0,
        "trading_suspended": 1 if getattr(info, "trading_suspended", False) else 0,
        "industry_l1": _enum_str(getattr(info, "industry_l1", "")),
        "industry_l2": _enum_str(getattr(info, "industry_l2", "")),
        "fund_category": _enum_str(getattr(info, "fund_category", "")),
        "fund_sponsor": str(getattr(info, "fund_sponsor", "") or ""),
        "expense_ratio": _opt_float(getattr(info, "expense_ratio", None)),
        "dividend_frequency": _enum_str(getattr(info, "dividend_frequency", "")),
        "update_date": _date_str(getattr(info, "update_date", "")),
    }


def _snapshot_to_row(region: str, security_type: str, snap: object) -> MarketSnapshotRow:
    """將 TW Snapshot 或 US UsSnapshot 正規化為 MarketSnapshotRow。"""
    return {
        "region": region.upper(),
        "security_type": security_type.upper(),
        "code": str(getattr(snap, "code", "")).strip().upper(),
        "exchange": _enum_str(getattr(snap, "exchange", "")),
        "ts": _opt_int(getattr(snap, "ts", 0)) or 0,
        "trade_date": _date_str(getattr(snap, "trade_date", "")),
        "session": _enum_str(getattr(snap, "session", "")),
        "open": _opt_float(getattr(snap, "open", None)),
        "high": _opt_float(getattr(snap, "high", None)),
        "low": _opt_float(getattr(snap, "low", None)),
        "close": _opt_float(getattr(snap, "close", None)),
        "reference": _opt_float(getattr(snap, "reference", None)),
        "change_price": _opt_float(getattr(snap, "change_price", None)),
        "change_rate": _opt_float(getattr(snap, "change_rate", None)),
        "change_type": _enum_str(getattr(snap, "change_type", "")),
        "average_price": _opt_float(getattr(snap, "average_price", None)),
        "volume": _opt_int(getattr(snap, "volume", None)),
        "total_volume": _opt_int(getattr(snap, "total_volume", None)),
        "amount": _opt_float(getattr(snap, "amount", None)),
        "total_amount": _opt_float(getattr(snap, "total_amount", None)),
        "yesterday_volume": _opt_float(getattr(snap, "yesterday_volume", None)),
        "volume_ratio": _opt_float(getattr(snap, "volume_ratio", None)),
        "buy_price": _opt_float(getattr(snap, "buy_price", None)),
        "buy_volume": _opt_float(getattr(snap, "buy_volume", None)),
        "sell_price": _opt_float(getattr(snap, "sell_price", None)),
        "sell_volume": _opt_float(getattr(snap, "sell_volume", None)),
        "ext_close": _opt_float(getattr(snap, "ext_close", None)),
        "ext_high": _opt_float(getattr(snap, "ext_high", None)),
        "ext_low": _opt_float(getattr(snap, "ext_low", None)),
    }


def _normalize_pl_summary_pct(item: object) -> float:
    """正規化官方 StockProfitLossSummary 報酬率百分比（直接為百分比）。"""
    pct = _opt_float(getattr(item, "pnl_pct", None))
    if pct is not None:
        return pct
    pr = _opt_float(getattr(item, "pr_ratio", None))
    return pr if pr is not None else 0.0


class ReadOnlyShioajiService:
    """嚴格唯讀 Shioaji 1.8.1 服務層。

    安全設計：
    - 全類別不封裝、不呼叫任何下單／改單／刪單／憑證／預收圈存／雲端自選寫入方法。
    - 登入強制設定 `subscribe_trade=False`。
    - 所有單次連線皆保證於 `finally` 呼叫 `api.logout()`。
    - 啟動時零 API 呼叫（完全離線可用），僅於使用者主動觸發同步或即時查詢時才登入。
    """

    def __init__(self, storage: Storage) -> None:
        """初始化唯讀服務、節流鎖與盤中每日查詢計數器。"""
        self.storage = storage
        self._api_lock = threading.RLock()
        self._last_api_ts: float = 0.0
        self._intraday_date: str = taipei_today().isoformat()
        self._intraday_ticks_count: int = 0
        self._intraday_kbars_count: int = 0

    def _reset_daily_counters_if_needed(self) -> None:
        today = taipei_today().isoformat()
        if today != self._intraday_date:
            self._intraday_date = today
            self._intraday_ticks_count = 0
            self._intraday_kbars_count = 0

    def _throttle(self, cancel_event: threading.Event | None = None) -> None:
        now = time.monotonic()
        wait_sec = API_THROTTLE_SEC - (now - self._last_api_ts)
        if wait_sec > 0:
            if cancel_event is not None:
                if cancel_event.wait(wait_sec):
                    raise SyncCancelledError
            else:
                time.sleep(wait_sec)
        self._last_api_ts = time.monotonic()

    @contextlib.contextmanager
    def _readonly_session(self) -> Generator[tuple[sj.Shioaji, sj.Account | None]]:
        """建立單次唯讀 Shioaji 連線，保證結束時於 finally 呼叫 api.logout()。"""
        api_key = os.environ.get("SJ_API_KEY", "").strip()
        secret_key = os.environ.get("SJ_SEC_KEY", "").strip()
        if not api_key or not secret_key:
            raise ReadOnlyServiceError.missing_credentials()

        api = sj.Shioaji(simulation=False)
        try:
            api.login(
                api_key=api_key,
                secret_key=secret_key,
                subscribe_trade=False,
            )
            acc = api.stock_account
            if acc is not None:
                self.storage.set_meta(signed=str(bool(acc.signed)))
            yield api, acc
        except sj.ShioajiError as exc:
            err_code = "SHIOAJI_ERROR"
            raise ReadOnlyServiceError(err_code, str(exc), status_code=502) from exc
        finally:
            with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                api.logout()

    def _check_quota_guard(self, api: sj.Shioaji) -> tuple[float, float]:
        """查詢並記錄 API 流量，若達 80% 保護閾值則回報並阻擋大型回補。"""
        usage_mb, limit_mb, _ = self._record_usage(api)
        if limit_mb > 0 and (usage_mb / limit_mb) >= USAGE_WARNING_RATIO:
            raise ReadOnlyServiceError.quota_guard_triggered(usage_mb, limit_mb)
        return usage_mb, limit_mb

    def _record_usage(self, api: sj.Shioaji) -> tuple[float, float, int]:
        """讀取並持久化 Shioaji 流量配額（MB 與連線數）。"""
        try:
            usage = api.usage()
        except (sj.ShioajiError, OSError, ValueError, TypeError) as exc:
            logger.debug("略過 API 流量查詢：%s", sanitize_error_message(str(exc)))
            return 0.0, DEFAULT_USAGE_LIMIT_MB, 0
        used_mb = usage.bytes / (1024 * 1024)
        limit_mb = usage.limit_bytes / (1024 * 1024) if usage.limit_bytes else DEFAULT_USAGE_LIMIT_MB
        connections = int(getattr(usage, "connections", 0) or 0)
        self.storage.set_meta(
            last_usage_mb=f"{used_mb:.2f}",
            last_usage_limit_mb=f"{limit_mb:.0f}",
            last_usage_connections=str(connections),
        )
        return used_mb, limit_mb, connections

    def get_usage_status(self, *, refresh: bool = False) -> dict[str, Any]:
        """取得 API 每日流量配額狀態（預設讀取快取，refresh=True 時即時查詢）。"""
        meta = self.storage.get_meta()
        if refresh and has_shioaji_credentials():
            with self._api_lock, self._readonly_session() as (api, _acc):
                used_mb, limit_mb, connections = self._record_usage(api)
                remaining_mb = max(0.0, limit_mb - used_mb)
                return {
                    "usage_mb": round(used_mb, 2),
                    "usage_limit_mb": round(limit_mb, 2),
                    "remaining_mb": round(remaining_mb, 2),
                    "connections": connections,
                    "quota_warning": limit_mb > 0 and (used_mb / limit_mb) >= USAGE_WARNING_RATIO,
                    "source": "live",
                }

        used_mb = _opt_float(meta.get("last_usage_mb")) or 0.0
        limit_mb = _opt_float(meta.get("last_usage_limit_mb")) or DEFAULT_USAGE_LIMIT_MB
        connections = _opt_int(meta.get("last_usage_connections")) or 0
        remaining_mb = max(0.0, limit_mb - used_mb)
        return {
            "usage_mb": round(used_mb, 2),
            "usage_limit_mb": round(limit_mb, 2),
            "remaining_mb": round(remaining_mb, 2),
            "connections": connections,
            "quota_warning": limit_mb > 0 and (used_mb / limit_mb) >= USAGE_WARNING_RATIO,
            "source": "cached",
        }

    # ---------------- 帳務同步子任務 ----------------
    def _sync_realized(self, ctx: _SyncRunContext) -> None:
        if ctx.acc is None or not ctx.acc.signed:
            raise ReadOnlyServiceError.unsigned_account()

        chunks = self.storage.missing_date_ranges(
            ctx.begin_date,
            ctx.end_date,
            require_details=ctx.fetch_details,
            force=ctx.force,
        )
        ctx.report.chunks_requested = len(chunks)
        if not chunks:
            ctx.report.chunks_skipped_cache = True
            ctx.emit("歷史已實現區間皆已快取，略過重複抓取…", 0.35)
            return

        total_chunks = max(1, len(chunks))
        for idx, (c_start, c_end) in enumerate(chunks, start=1):
            if ctx.cancel_event.is_set():
                raise SyncCancelledError
            base_frac = 0.08 + 0.37 * ((idx - 1) / total_chunks)
            ctx.emit(f"同步已實現損益 ({idx}/{len(chunks)})：{c_start} ~ {c_end}…", base_frac)

            self._throttle(ctx.cancel_event)
            raw_items = ctx.api.list_profit_loss(ctx.acc, c_start, c_end, unit=sj.Unit.Share)
            ctx.report.api_calls += 1

            stock_items = [item for item in raw_items if isinstance(item, sj.StockProfitLoss)]
            batch_rows = self._build_profit_loss_rows(stock_items, ctx.all_codes)
            db_refs = self.storage.upsert_profit_loss_batch(batch_rows)
            ctx.report.profit_loss_synced += len(batch_rows)

            if ctx.fetch_details and stock_items:
                self._sync_realized_chunk_details(ctx, stock_items, db_refs, chunk_pos=(idx, total_chunks))

            self.storage.record_sync_range(c_start, c_end, len(batch_rows), with_details=ctx.fetch_details)

    @staticmethod
    def _build_profit_loss_rows(
        stock_items: list[sj.StockProfitLoss],
        all_codes: set[str],
    ) -> list[ProfitLossRow]:
        seen_counter: Counter[tuple[str, str, str, str, str, int, str, str]] = Counter()
        batch_rows: list[ProfitLossRow] = []
        for item in stock_items:
            d_str = _date_str(item.date)
            code = str(item.code).strip()
            qty = int(item.quantity)
            price = float(item.price)
            pnl = float(item.pnl)
            pr_ratio = float(item.pr_ratio)
            cond = _enum_str(item.cond)
            dseq = str(item.dseq or "").strip()
            seqno = str(item.seqno or "").strip()

            sig = (d_str, code, dseq, seqno, cond, qty, f"{price:.4f}", f"{pnl:.2f}")
            occ = seen_counter[sig]
            seen_counter[sig] += 1
            dedup_key = "|".join([*map(str, sig), str(occ)])

            all_codes.add(code)
            batch_rows.append(
                {
                    "dedup_key": dedup_key,
                    "date": d_str,
                    "code": code,
                    "quantity": qty,
                    "price": price,
                    "pnl": pnl,
                    "pr_ratio": pr_ratio,
                    "cond": cond,
                    "dseq": dseq,
                    "seqno": seqno,
                }
            )
        return batch_rows

    def _sync_realized_chunk_details(
        self,
        ctx: _SyncRunContext,
        stock_items: list[sj.StockProfitLoss],
        db_refs: list[tuple[int, bool]],
        *,
        chunk_pos: tuple[int, int],
    ) -> None:
        if ctx.acc is None:
            return
        idx, total_chunks = chunk_pos
        base_frac = 0.08 + 0.37 * ((idx - 1) / total_chunks)
        span = 0.37 / total_chunks
        for i, (raw_item, (pl_id, has_details)) in enumerate(zip(stock_items, db_refs, strict=True), start=1):
            if ctx.cancel_event.is_set():
                raise SyncCancelledError
            if has_details and not ctx.force:
                ctx.report.details_skipped_cache += 1
                continue
            frac = base_frac + span * (i / len(stock_items))
            ctx.emit(f"抓取買入明細 ({idx}/{total_chunks})：{i}/{len(stock_items)}（{raw_item.code}）…", frac)
            self._throttle(ctx.cancel_event)
            raw_details = ctx.api.list_profit_loss_detail(ctx.acc, detail_id=raw_item.id, unit=sj.Unit.Share)
            ctx.report.api_calls += 1
            detail_rows: list[ProfitLossDetailRow] = [
                {
                    "buy_date": _date_str(d.date),
                    "code": str(d.code).strip(),
                    "quantity": int(d.quantity),
                    "buy_price": float(d.price),
                    "cost": float(d.cost),
                    "fee": float(d.fee),
                    "tax": float(d.tax),
                    "ex_dividend_amt": float(getattr(d, "ex_dividend_amt", 0) or 0),
                    "interest": float(getattr(d, "interest", 0) or 0),
                    "dseq": str(d.dseq or "").strip(),
                    "trade_type": _enum_str(getattr(d, "trade_type", "")),
                    "cond": _enum_str(d.cond),
                }
                for d in raw_details
                if isinstance(d, sj.StockProfitDetail)
            ]
            self.storage.replace_profit_loss_details(pl_id, detail_rows)
            ctx.report.details_fetched += 1

    def _sync_profit_loss_summary_with_api(
        self,
        api: sj.Shioaji,
        acc: sj.Account,
        *,
        begin_date: str,
        end_date: str,
        cancel_event: threading.Event | None = None,
    ) -> int:
        self._throttle(cancel_event)
        summary_res = api.list_profit_loss_summary(acc, begin_date, end_date)
        rows: list[ProfitLossSummaryRow] = [
            {
                "begin_date": begin_date,
                "end_date": end_date,
                "code": str(getattr(item, "code", "")).strip(),
                "cond": _enum_str(getattr(item, "cond", "Cash")) or "Cash",
                "quantity": int(getattr(item, "quantity", 0) or 0),
                "entry_price": float(getattr(item, "entry_price", 0.0) or 0.0),
                "cover_price": float(getattr(item, "cover_price", 0.0) or 0.0),
                "entry_cost": float(getattr(item, "entry_cost", 0.0) or 0.0),
                "cover_cost": float(getattr(item, "cover_cost", 0.0) or 0.0),
                "buy_cost": float(getattr(item, "buy_cost", 0.0) or 0.0),
                "sell_cost": float(getattr(item, "sell_cost", 0.0) or 0.0),
                "pnl": float(getattr(item, "pnl", 0.0) or 0.0),
                "pnl_pct": _normalize_pl_summary_pct(item),
            }
            for item in (getattr(summary_res, "profitloss_summary", []) or [])
        ]
        self.storage.replace_profit_loss_summaries(begin_date, end_date, rows)
        return len(rows)

    def _sync_positions_and_account(self, ctx: _SyncRunContext) -> None:
        if ctx.acc is None or not ctx.acc.signed:
            raise ReadOnlyServiceError.unsigned_account()
        if ctx.cancel_event.is_set():
            raise SyncCancelledError
        ctx.emit("同步目前持股與逐筆買入明細…", 0.50)
        self._throttle(ctx.cancel_event)
        raw_positions = ctx.api.list_positions(ctx.acc, unit=sj.Unit.Share)
        ctx.report.api_calls += 1

        stock_positions = [pos for pos in raw_positions if isinstance(pos, sj.StockPosition)]
        pos_rows: list[PositionRow] = []
        pos_detail_rows: list[PositionDetailRow] = []

        for i, pos in enumerate(stock_positions, start=1):
            if ctx.cancel_event.is_set():
                raise SyncCancelledError
            code = str(pos.code).strip()
            ctx.all_codes.add(code)
            pos_rows.append(
                {
                    "code": code,
                    "cond": _enum_str(pos.cond),
                    "direction": _enum_str(pos.direction),
                    "quantity": int(pos.quantity),
                    "avg_price": float(pos.price),
                    "last_price": float(pos.last_price),
                    "pnl": float(pos.pnl or 0.0),
                    "yd_quantity": int(pos.yd_quantity),
                }
            )
            ctx.emit(
                f"更新持股買入明細 ({i}/{len(stock_positions)})：{code}…",
                0.52 + 0.10 * (i / max(1, len(stock_positions))),
            )
            self._throttle(ctx.cancel_event)
            raw_pd = ctx.api.list_position_detail(ctx.acc, detail_id=pos.id, unit=sj.Unit.Share)
            ctx.report.api_calls += 1
            pos_detail_rows.extend(
                {
                    "code": str(d.code).strip(),
                    "buy_date": _date_str(d.date),
                    "quantity": int(d.quantity),
                    # Shioaji StockPositionDetail.price 為該筆總成本，last_price 為目前總市值
                    "cost": float(d.price),
                    "market_value": float(d.last_price),
                    "pnl": float(d.pnl or 0.0),
                    "fee": float(d.fee),
                    "ex_dividends": float(getattr(d, "ex_dividends", 0) or 0),
                    "interest": float(getattr(d, "interest", 0) or 0),
                    "dseq": str(d.dseq or "").strip(),
                    "cond": _enum_str(d.cond),
                    "direction": _enum_str(d.direction),
                }
                for d in raw_pd
                if isinstance(d, sj.StockPositionDetail)
            )

        self.storage.replace_positions(pos_rows, pos_detail_rows)
        ctx.report.positions_synced = len(pos_rows)

        if ctx.cancel_event.is_set():
            raise SyncCancelledError
        ctx.emit("同步交割款與銀行帳戶餘額…", 0.64)
        self._throttle(ctx.cancel_event)
        raw_settlements = ctx.api.settlements(ctx.acc)
        ctx.report.api_calls += 1
        settlement_rows: list[SettlementRow] = [
            {
                "t_day": int(s.T),
                "date": _date_str(s.date),
                "amount": float(s.amount),
            }
            for s in raw_settlements
            if isinstance(s, sj.SettlementV1)
        ]
        self.storage.replace_settlements(settlement_rows)
        ctx.report.settlements_synced = len(settlement_rows)

        acc_balance: float | None = None
        bal_date = ""
        try:
            self._throttle(ctx.cancel_event)
            bal = ctx.api.account_balance()
            ctx.report.api_calls += 1
            if isinstance(bal, sj.AccountBalance):
                acc_balance = float(bal.acc_balance)
                bal_date = str(bal.date)
        except (sj.ShioajiError, OSError, ValueError, TypeError) as exc:
            ctx.report.warnings.append(f"銀行餘額查詢略過：{sanitize_error_message(str(exc))}")

        self.storage.upsert_account_snapshot(
            acc_balance=acc_balance,
            total_cost=sum(d["cost"] for d in pos_detail_rows),
            total_market_value=sum(d["market_value"] for d in pos_detail_rows),
            total_unrealized_pnl=sum(p["pnl"] for p in pos_rows),
            total_ex_dividends=sum(d["ex_dividends"] for d in pos_detail_rows),
        )
        if acc_balance is not None:
            self.storage.set_meta(last_balance=f"{acc_balance:.0f}", last_balance_date=bal_date)

    def _sync_trading_limits_with_api(
        self,
        api: sj.Shioaji,
        acc: sj.Account | None,
        *,
        cancel_event: threading.Event | None = None,
    ) -> tuple[bool, str]:
        """僅於交易日 08:30-15:00 同步交易額度；盤外優雅降級，絕不中斷主流程。"""
        if not is_tw_trading_limits_window():
            return False, "僅於交易日 08:30-15:00 提供即時交易額度，已保留上次快取值。"
        if acc is None or not acc.signed:
            return False, "無有效已簽署證券帳號，略過交易額度查詢。"
        try:
            self._throttle(cancel_event)
            tl = api.trading_limits(acc)
        except (sj.ShioajiError, OSError, ValueError, TypeError) as exc:
            return False, f"交易額度暫時無法查詢（顯示快取）：{sanitize_error_message(str(exc))}"

        row: TradingLimitsRow = {
            "snapshot_date": taipei_today().isoformat(),
            "trading_limit": int(getattr(tl, "trading_limit", 0) or 0),
            "trading_used": int(getattr(tl, "trading_used", 0) or 0),
            "trading_available": int(getattr(tl, "trading_available", 0) or 0),
            "margin_limit": int(getattr(tl, "margin_limit", 0) or 0),
            "margin_used": int(getattr(tl, "margin_used", 0) or 0),
            "margin_available": int(getattr(tl, "margin_available", 0) or 0),
            "short_limit": int(getattr(tl, "short_limit", 0) or 0),
            "short_used": int(getattr(tl, "short_used", 0) or 0),
            "short_available": int(getattr(tl, "short_available", 0) or 0),
        }
        self.storage.upsert_trading_limits(row)
        return True, "已更新當日交易額度。"

    # ---------------- 市場、監理、籌碼與大盤結構同步 ----------------
    def _sync_punish_with_api(
        self,
        api: sj.Shioaji,
        *,
        cancel_event: threading.Event | None = None,
    ) -> int:
        self._throttle(cancel_event)
        punish = api.punish()
        codes = list(getattr(punish, "code", []) or [])
        starts = list(getattr(punish, "start_date", []) or [])
        ends = list(getattr(punish, "end_date", []) or [])
        announced = list(getattr(punish, "announced_date", []) or [])
        intervals = list(getattr(punish, "interval", []) or [])
        unit_limits = list(getattr(punish, "unit_limit", []) or [])
        total_limits = list(getattr(punish, "total_limit", []) or [])
        descriptions = list(getattr(punish, "description", []) or [])

        rows: list[PunishRow] = [
            {
                "code": str(code).strip().upper(),
                "start_date": _date_str(starts[idx]) if idx < len(starts) else "",
                "end_date": _date_str(ends[idx]) if idx < len(ends) else "",
                "announced_date": _date_str(announced[idx]) if idx < len(announced) else "",
                "interval": str(intervals[idx]) if idx < len(intervals) and intervals[idx] is not None else "",
                "unit_limit": _opt_float(unit_limits[idx]) if idx < len(unit_limits) else None,
                "total_limit": _opt_float(total_limits[idx]) if idx < len(total_limits) else None,
                "description": str(descriptions[idx]) if idx < len(descriptions) and descriptions[idx] else "",
            }
            for idx, code in enumerate(codes)
        ]
        self.storage.replace_regulatory_punish(rows)
        return len(rows)

    def _sync_notice_with_api(
        self,
        api: sj.Shioaji,
        *,
        cancel_event: threading.Event | None = None,
    ) -> int:
        self._throttle(cancel_event)
        notice = api.notice()
        codes = list(getattr(notice, "code", []) or [])
        announced = list(getattr(notice, "announced_date", []) or [])
        closes = list(getattr(notice, "close", []) or [])
        reasons = list(getattr(notice, "reason", []) or [])

        rows: list[NoticeRow] = [
            {
                "code": str(code).strip().upper(),
                "announced_date": _date_str(announced[idx]) if idx < len(announced) else "",
                "close": _opt_float(closes[idx]) if idx < len(closes) else None,
                "reason": str(reasons[idx]) if idx < len(reasons) and reasons[idx] else "",
            }
            for idx, code in enumerate(codes)
        ]
        self.storage.replace_regulatory_notice(rows)
        return len(rows)

    def _sync_index_components_with_api(
        self,
        api: sj.Shioaji,
        index_code: str = "IX0001",
        *,
        cancel_event: threading.Event | None = None,
    ) -> tuple[int, int]:
        norm_idx = index_code.strip().upper()
        contract = api.contracts.get(norm_idx, region=sj.Region.TW, security_type=sj.SecurityType.Index)
        if contract is None:
            return 0, 0
        self._throttle(cancel_event)
        res = api.index_components(contract)
        calc_at = str(getattr(res, "calculated_at", "") or taipei_now().isoformat(timespec="seconds"))

        entries: list[IndexComponentRow] = []
        for entry in getattr(res, "entries", []) or []:
            e_contract = getattr(entry, "contract", None)
            e_code = str(getattr(e_contract, "code", "") or "").strip().upper()
            if not e_code:
                continue
            entries.append(
                {
                    "index_code": norm_idx,
                    "code": e_code,
                    "category": str(getattr(entry, "category", "") or ""),
                    "price": _opt_float(getattr(entry, "price", None)),
                    "reference": _opt_float(getattr(entry, "reference", None)),
                    "price_chg": _opt_float(getattr(entry, "price_chg", None)),
                    "pct_chg": _opt_float(getattr(entry, "pct_chg", None)),
                    "points": _opt_float(getattr(entry, "points", None)),
                    "reference_weight_ppm": _opt_int(getattr(entry, "reference_weight_ppm", None)),
                    "total_amount": _opt_int(getattr(entry, "total_amount", None)),
                    "amount_share_bps": _opt_int(getattr(entry, "amount_share_bps", None)),
                    "trading_status": _enum_str(getattr(entry, "trading_status", "")),
                    "calculated_at": calc_at,
                }
            )

        groups: list[IndexIndustryGroupRow] = [
            {
                "index_code": norm_idx,
                "category": str(getattr(grp, "category", "") or ""),
                "name": str(getattr(grp, "name", "") or ""),
                "item_count": _opt_int(getattr(grp, "item_count", 0)) or 0,
                "equal_weight_pct_chg": _opt_float(getattr(grp, "equal_weight_pct_chg", None)),
                "weighted_pct_chg": _opt_float(getattr(grp, "weighted_pct_chg", None)),
                "points": _opt_float(getattr(grp, "points", None)),
                "reference_weight_ppm": _opt_int(getattr(grp, "reference_weight_ppm", None)),
                "total_amount": _opt_int(getattr(grp, "total_amount", None)),
                "amount_share_bps": _opt_int(getattr(grp, "amount_share_bps", None)),
                "advance_count": _opt_int(getattr(grp, "advance_count", 0)) or 0,
                "decline_count": _opt_int(getattr(grp, "decline_count", 0)) or 0,
                "unchanged_count": _opt_int(getattr(grp, "unchanged_count", 0)) or 0,
                "breadth_bps": _opt_int(getattr(grp, "breadth_bps", 0)) or 0,
                "calculated_at": calc_at,
            }
            for grp in (getattr(res, "groups", []) or [])
        ]

        self.storage.replace_index_components(norm_idx, entries, groups)
        return len(entries), len(groups)

    def _sync_daily_quotes_with_api(
        self,
        api: sj.Shioaji,
        target_date: str = "",
        *,
        cancel_event: threading.Event | None = None,
    ) -> int:
        self._check_quota_guard(api)
        self._throttle(cancel_event)
        d_arg = dt.date.fromisoformat(target_date[:10]) if target_date else None
        dq = api.daily_quotes(date=d_arg, exclude=True)
        dates = list(getattr(dq, "Date", []) or [])
        codes = list(getattr(dq, "Code", []) or [])
        opens = list(getattr(dq, "Open", []) or [])
        highs = list(getattr(dq, "High", []) or [])
        lows = list(getattr(dq, "Low", []) or [])
        closes = list(getattr(dq, "Close", []) or [])
        volumes = list(getattr(dq, "Volume", []) or [])
        txns = list(getattr(dq, "Transaction", []) or [])
        amounts = list(getattr(dq, "Amount", []) or [])

        today_str = taipei_today().isoformat()
        rows: list[DailyQuoteRow] = [
            {
                "trade_date": _date_str(dates[idx]) if idx < len(dates) else today_str,
                "code": str(code).strip().upper(),
                "open": float(opens[idx]) if idx < len(opens) else 0.0,
                "high": float(highs[idx]) if idx < len(highs) else 0.0,
                "low": float(lows[idx]) if idx < len(lows) else 0.0,
                "close": float(closes[idx]) if idx < len(closes) else 0.0,
                "volume": int(volumes[idx]) if idx < len(volumes) else 0,
                "transactions": int(txns[idx]) if idx < len(txns) else 0,
                "amount": int(amounts[idx]) if idx < len(amounts) else 0,
            }
            for idx, code in enumerate(codes)
        ]
        self.storage.upsert_daily_quotes(rows)
        return len(rows)

    def _sync_scanners_with_api(
        self,
        api: sj.Shioaji,
        params: ScannerFetchParams,
        *,
        cancel_event: threading.Event | None = None,
    ) -> tuple[str, int]:
        """抓取排行榜。注意：Shioaji ascending=True 代表由大到小（降冪）。"""
        self._throttle(cancel_event)
        st = _parse_scanner_type(params.scanner_type)
        items = api.scanners(
            scanner_type=st,
            date=params.date or None,
            ascending=params.descending,
            count=max(1, min(params.count, 200)),
        )
        trade_date = params.date or taipei_today().isoformat()
        rows: list[ScannerSnapshotRow] = []
        for pos, item in enumerate(items, start=1):
            item_date = _date_str(getattr(item, "date", "")) or trade_date
            trade_date = item_date
            rows.append(
                {
                    "scanner_type": params.scanner_type,
                    "trade_date": item_date,
                    "rank_pos": pos,
                    "code": str(getattr(item, "code", "")).strip().upper(),
                    "name": str(getattr(item, "name", "") or ""),
                    "ts": _opt_int(getattr(item, "ts", 0)) or 0,
                    "open": _opt_float(getattr(item, "open", None)),
                    "high": _opt_float(getattr(item, "high", None)),
                    "low": _opt_float(getattr(item, "low", None)),
                    "close": _opt_float(getattr(item, "close", None)),
                    "price_range": _opt_float(getattr(item, "price_range", None)),
                    "change_price": _opt_float(getattr(item, "change_price", None)),
                    "average_price": _opt_float(getattr(item, "average_price", None)),
                    "total_volume": _opt_int(getattr(item, "total_volume", None)),
                    "total_amount": _opt_int(getattr(item, "total_amount", None)),
                    "yesterday_volume": _opt_int(getattr(item, "yesterday_volume", None)),
                    "volume_ratio": _opt_float(getattr(item, "volume_ratio", None)),
                    "bid_volumes": _opt_int(getattr(item, "bid_volumes", None)),
                    "ask_volumes": _opt_int(getattr(item, "ask_volumes", None)),
                    "rank_value": _opt_float(getattr(item, "rank_value", None)),
                }
            )
        self.storage.replace_scanner_snapshot(params.scanner_type, trade_date, rows)
        return trade_date, len(rows)

    def _sync_credit_with_api(
        self,
        api: sj.Shioaji,
        codes: Sequence[str],
        *,
        cancel_event: threading.Event | None = None,
    ) -> tuple[int, int]:
        clean = sorted({c.strip().upper() for c in codes if c.strip()})
        if not clean:
            return 0, 0
        contracts: list[Any] = []
        for code in clean:
            c = api.contracts.get(code, region=sj.Region.TW, security_type=sj.SecurityType.Stock)
            if c is not None:
                contracts.append(c)
        if not contracts:
            return 0, 0

        self._throttle(cancel_event)
        raw_credits = api.credit_enquires(contracts)
        credit_rows: list[CreditEnquireRow] = [
            {
                "code": str(getattr(c, "stock_id", "")).strip().upper(),
                "update_time": str(getattr(c, "update_time", "") or ""),
                "system": str(getattr(c, "system", "") or ""),
                "margin_unit": _opt_int(getattr(c, "margin_unit", 0)) or 0,
                "short_unit": _opt_int(getattr(c, "short_unit", 0)) or 0,
                "margin_loan_ratio": _opt_int(getattr(c, "margin_loan_ratio", 0)) or 0,
                "short_margin_ratio": _opt_int(getattr(c, "short_margin_ratio", 0)) or 0,
            }
            for c in raw_credits
            if getattr(c, "stock_id", "")
        ]
        self.storage.upsert_credit_enquires(credit_rows)

        self._throttle(cancel_event)
        raw_shorts = api.short_stock_sources(contracts)
        short_rows: list[ShortStockSourceRow] = [
            {
                "code": str(getattr(s, "code", "")).strip().upper(),
                "short_stock_source": _opt_int(getattr(s, "short_stock_source", 0)) or 0,
                "ts": _opt_int(getattr(s, "ts", 0)) or 0,
            }
            for s in raw_shorts
            if getattr(s, "code", "")
        ]
        self.storage.upsert_short_stock_sources(short_rows)
        return len(credit_rows), len(short_rows)

    def _sync_snapshots_with_api(
        self,
        api: sj.Shioaji,
        targets: Sequence[tuple[str, str, str]],
        *,
        cancel_event: threading.Event | None = None,
    ) -> list[MarketSnapshotRow]:
        resolved: list[tuple[str, str, Any]] = []
        for region, sec_type, code in targets:
            reg_u = region.strip().upper()
            sec_u = sec_type.strip().upper()
            code_u = code.strip().upper()
            c = api.contracts.get(
                code_u,
                region=_parse_region(reg_u),
                security_type=_parse_security_type(sec_u),
            )
            if c is not None:
                resolved.append((reg_u, sec_u, c))

        all_rows: list[MarketSnapshotRow] = []
        for i in range(0, len(resolved), SNAPSHOT_BATCH_SIZE):
            batch = resolved[i : i + SNAPSHOT_BATCH_SIZE]
            self._throttle(cancel_event)
            snaps = api.snapshots([item[2] for item in batch])
            by_code_meta = {str(getattr(item[2], "code", "")).upper(): (item[0], item[1]) for item in batch}
            for snap in snaps:
                s_code = str(getattr(snap, "code", "")).strip().upper()
                reg_u, sec_u = by_code_meta.get(s_code, ("TW", "STK"))
                all_rows.append(_snapshot_to_row(reg_u, sec_u, snap))

        self.storage.upsert_market_snapshots(all_rows)
        return all_rows

    def _resolve_missing_contracts_with_api(
        self,
        api: sj.Shioaji,
        codes: set[str],
        *,
        cancel_event: threading.Event | None = None,
    ) -> int:
        missing = self.storage.get_missing_contract_codes(codes)
        if not missing:
            return 0
        legacy_rows: list[ContractRow] = []
        catalog_rows: list[ContractCatalogRow] = []
        for code in missing:
            if cancel_event is not None and cancel_event.is_set():
                raise SyncCancelledError
            try:
                bc = api.contracts.get(code, region=sj.Region.TW, security_type=sj.SecurityType.Stock)
                if bc is None:
                    continue
                info = api.contracts.info(bc)
            except sj.ShioajiError, OSError, ValueError, TypeError:
                continue
            if info is not None:
                catalog_rows.append(_contract_info_to_catalog_row("TW", "STK", code, info))
                legacy_rows.append(
                    {
                        "code": code,
                        "name": str(getattr(info, "name", "") or code),
                        "exchange": _enum_str(getattr(info, "exchange", "")),
                        "category": str(getattr(info, "category", "") or ""),
                        "reference": _opt_float(getattr(info, "reference", None)),
                    }
                )
        if catalog_rows:
            self.storage.upsert_contract_catalog(catalog_rows)
        elif legacy_rows:
            self.storage.upsert_contracts(legacy_rows)
        return len(catalog_rows) or len(legacy_rows)

    def _run_accounting_scopes(self, ctx: _SyncRunContext, scope_set: set[str]) -> None:
        if "realized" in scope_set:
            self._sync_realized(ctx)
        if "summary" in scope_set and ctx.acc is not None and ctx.acc.signed:
            ctx.emit("同步官方已實現損益彙總…", 0.46)
            ctx.report.summaries_synced = self._sync_profit_loss_summary_with_api(
                ctx.api,
                ctx.acc,
                begin_date=ctx.begin_date,
                end_date=ctx.end_date,
                cancel_event=ctx.cancel_event,
            )
            ctx.report.api_calls += 1
        if "positions" in scope_set:
            self._sync_positions_and_account(ctx)
        if "trading_limits" in scope_set:
            ok, msg = self._sync_trading_limits_with_api(ctx.api, ctx.acc, cancel_event=ctx.cancel_event)
            ctx.report.trading_limits_synced = ok
            if ok:
                ctx.report.api_calls += 1
            else:
                ctx.report.warnings.append(msg)

    def _run_market_scopes(self, ctx: _SyncRunContext, scope_set: set[str]) -> None:
        if "regulatory" in scope_set:
            ctx.emit("同步全市場處置股與注意股…", 0.72)
            ctx.report.punish_synced = self._sync_punish_with_api(ctx.api, cancel_event=ctx.cancel_event)
            ctx.report.notice_synced = self._sync_notice_with_api(ctx.api, cancel_event=ctx.cancel_event)
            ctx.report.api_calls += 2

        if "index" in scope_set or "index_components" in scope_set:
            ctx.emit("同步加權與櫃買大盤結構…", 0.78)
            for idx_code in ("IX0001", "IX0043"):
                e_cnt, _g_cnt = self._sync_index_components_with_api(ctx.api, idx_code, cancel_event=ctx.cancel_event)
                ctx.report.index_components_synced += e_cnt
                ctx.report.api_calls += 1

        if "daily_quotes" in scope_set:
            ctx.emit("同步全市場盤後每日行情…", 0.84)
            ctx.report.daily_quotes_synced = self._sync_daily_quotes_with_api(ctx.api, cancel_event=ctx.cancel_event)
            ctx.report.api_calls += 1

        if "scanners" in scope_set:
            ctx.emit("同步排行榜快照…", 0.88)
            for sc in ("AmountRank", "VolumeRank", "ChangePercentRank"):
                _, cnt = self._sync_scanners_with_api(
                    ctx.api,
                    ScannerFetchParams(scanner_type=sc, count=50),
                    cancel_event=ctx.cancel_event,
                )
                ctx.report.scanners_synced += cnt
                ctx.report.api_calls += 1

        if "credit" in scope_set:
            ctx.emit("同步持股與自選股資券餘額…", 0.91)
            tracked = self.storage.get_tracked_tw_stock_codes()
            c_cnt, _s_cnt = self._sync_credit_with_api(ctx.api, tracked, cancel_event=ctx.cancel_event)
            ctx.report.credit_synced = c_cnt
            ctx.report.api_calls += 2 if tracked else 0

        if "snapshots" in scope_set:
            ctx.emit("同步自選股市場快照…", 0.93)
            targets: list[tuple[str, str, str]] = []
            for wl in self.storage.list_watchlists():
                targets.extend(
                    (item["region"], item["security_type"], item["code"])
                    for item in self.storage.list_watchlist_items(wl["id"])
                )
            snaps = self._sync_snapshots_with_api(ctx.api, targets, cancel_event=ctx.cancel_event)
            ctx.report.snapshots_synced = len(snaps)
            ctx.report.api_calls += max(0, (len(targets) + SNAPSHOT_BATCH_SIZE - 1) // SNAPSHOT_BATCH_SIZE)

    # ---------------- 對外唯讀按需刷新介面 ----------------
    def run_incremental_sync(
        self,
        params: SyncRequestParams | None = None,
        *,
        cancel_event: threading.Event | None = None,
        progress_cb: Callable[[str, float | None], None] | None = None,
    ) -> SyncReport:
        """執行唯讀增量同步，依指定 scopes 更新 SQLite 本地快取。"""
        req = params or SyncRequestParams()
        cancel = cancel_event or threading.Event()
        today = taipei_today()
        eff_end = req.end_date.strip() or today.isoformat()
        eff_begin = req.begin_date.strip() or (today - dt.timedelta(days=DEFAULT_SYNC_LOOKBACK_DAYS)).isoformat()
        scope_set = {s.strip().lower() for s in req.scopes}

        def emit(msg: str, frac: float | None = None) -> None:
            if progress_cb is not None:
                progress_cb(msg, frac)

        report = SyncReport()
        emit("連線至永豐金 Shioaji（唯讀模式）…", 0.03)
        with self._api_lock, self._readonly_session() as (api, acc):
            ctx = _SyncRunContext(
                api=api,
                acc=acc,
                begin_date=eff_begin,
                end_date=eff_end,
                fetch_details=req.fetch_details,
                force=req.force,
                report=report,
                all_codes=set(),
                cancel_event=cancel,
                emit=emit,
            )
            try:
                self._run_accounting_scopes(ctx, scope_set)
                self._run_market_scopes(ctx, scope_set)
                if ctx.all_codes:
                    emit("補齊商品名稱與主檔規格…", 0.96)
                    report.contracts_resolved = self._resolve_missing_contracts_with_api(
                        api,
                        ctx.all_codes,
                        cancel_event=cancel,
                    )
                used_mb, limit_mb, _ = self._record_usage(api)
                report.usage_mb = round(used_mb, 2)
                report.usage_limit_mb = round(limit_mb, 2)
                self.storage.set_meta(last_sync_at=taipei_now().strftime("%Y-%m-%d %H:%M:%S"))
                emit("同步完成！", 1.0)
            except SyncCancelledError:
                report.cancelled = True
                emit("已中止同步（已完成資料皆已寫入本地快取）", None)
        return report

    def refresh_trading_limits(self) -> dict[str, Any]:
        """查詢或降級回傳電子／資券交易額度。"""
        in_window = is_tw_trading_limits_window()
        message = ""
        stale = True

        if in_window and has_shioaji_credentials():
            with self._api_lock, self._readonly_session() as (api, acc):
                ok, message = self._sync_trading_limits_with_api(api, acc)
                self._record_usage(api)
                stale = not ok
        elif not in_window:
            message = "交易額度僅於台股交易日 08:30-15:00 提供即時查詢，目前顯示最近一次快取。"
        else:
            message = "目前為離線模式，顯示最近一次快取。"

        cached = self.storage.get_latest_trading_limits()
        if cached is None:
            return {
                "snapshot_date": "",
                "trading_limit": 0,
                "trading_used": 0,
                "trading_available": 0,
                "margin_limit": 0,
                "margin_used": 0,
                "margin_available": 0,
                "short_limit": 0,
                "short_used": 0,
                "short_available": 0,
                "updated_at": "",
                "stale": True,
                "within_trading_hours": in_window,
                "message": message,
            }
        return {
            **cached,
            "stale": stale or cached["snapshot_date"] != taipei_today().isoformat(),
            "within_trading_hours": in_window,
            "message": message,
        }

    def refresh_snapshots(self, targets: Sequence[tuple[str, str, str]]) -> dict[str, Any]:
        """批次刷新指定標的之市場快照（單批 ≤ 200 檔）。"""
        if not has_shioaji_credentials():
            return {"refreshed": 0, "offline": True, "items": []}
        with self._api_lock, self._readonly_session() as (api, _acc):
            rows = self._sync_snapshots_with_api(api, targets)
            self._record_usage(api)
            return {"refreshed": len(rows), "offline": False, "items": rows}

    def refresh_contract_info(self, region: str, code: str, *, security_type: str = "") -> bool:
        """從 Shioaji Contracts V2 取得單一商品完整規格並寫入 contract_catalog。"""
        if not has_shioaji_credentials():
            return False
        reg_u = region.strip().upper()
        code_u = code.strip().upper()
        sec_candidates = [security_type.strip().upper()] if security_type.strip() else ["STK", "IND"]
        with self._api_lock, self._readonly_session() as (api, _acc):
            for sec_u in sec_candidates:
                bc = api.contracts.get(
                    code_u,
                    region=_parse_region(reg_u),
                    security_type=_parse_security_type(sec_u),
                )
                if bc is None:
                    continue
                info = api.contracts.info(bc)
                if info is not None:
                    row = _contract_info_to_catalog_row(reg_u, sec_u, code_u, info)
                    self.storage.upsert_contract_catalog([row])
                    return True
        return False

    def fetch_and_cache_kbars(
        self,
        *,
        region: str = "TW",
        code: str,
        start: str = "",
        end: str = "",
        security_type: str = "STK",
    ) -> int:
        """查詢 Shioaji K 棒並寫入 SQLite 快取（含盤中 270 次/日安全防護）。"""
        self._reset_daily_counters_if_needed()
        if self._intraday_kbars_count >= INTRADAY_KBARS_DAILY_LIMIT:
            kind = "kbars"
            raise ReadOnlyServiceError.rate_limit_exceeded(kind, INTRADAY_KBARS_DAILY_LIMIT)

        today = taipei_today()
        eff_end = end.strip() or today.isoformat()
        eff_start = start.strip() or (today - dt.timedelta(days=30)).isoformat()
        reg_u = region.strip().upper()
        code_u = code.strip().upper()
        sec_u = security_type.strip().upper()

        with self._api_lock, self._readonly_session() as (api, _acc):
            self._check_quota_guard(api)
            bc = api.contracts.get(
                code_u,
                region=_parse_region(reg_u),
                security_type=_parse_security_type(sec_u),
            )
            if bc is None and sec_u == "STK":
                bc = api.contracts.get(code_u, region=_parse_region(reg_u), security_type=sj.SecurityType.Index)
            if bc is None:
                return 0
            self._throttle()
            kb = api.kbars(bc, start=eff_start, end=eff_end)
            self._intraday_kbars_count += 1

            ts_list = list(getattr(kb, "ts", []) or [])
            opens = list(getattr(kb, "Open", []) or [])
            highs = list(getattr(kb, "High", []) or [])
            lows = list(getattr(kb, "Low", []) or [])
            closes = list(getattr(kb, "Close", []) or [])
            volumes = list(getattr(kb, "Volume", []) or [])
            amounts = list(getattr(kb, "Amount", []) or [])
            sessions = list(getattr(kb, "Session", []) or [])

            rows: list[KBarRow] = [
                {
                    "region": reg_u,
                    "code": code_u,
                    "ts": int(ts_val),
                    "open": float(opens[idx]) if idx < len(opens) else 0.0,
                    "high": float(highs[idx]) if idx < len(highs) else 0.0,
                    "low": float(lows[idx]) if idx < len(lows) else 0.0,
                    "close": float(closes[idx]) if idx < len(closes) else 0.0,
                    "volume": int(volumes[idx]) if idx < len(volumes) else 0,
                    "amount": float(amounts[idx]) if idx < len(amounts) else 0.0,
                    "session": int(sessions[idx]) if idx < len(sessions) else 0,
                }
                for idx, ts_val in enumerate(ts_list)
            ]
            self.storage.upsert_kbars(rows)
            self._record_usage(api)
            return len(rows)

    def fetch_ticks(self, params: TicksFetchParams) -> dict[str, Any]:
        """查詢單日逐筆 Ticks（嚴守盤中 ≤ 10 次/日安全上限，離線優雅回傳空列表）。"""
        self._reset_daily_counters_if_needed()
        reg_u = params.region.strip().upper()
        code_u = params.code.strip().upper()
        eff_date = params.date.strip() or taipei_today().isoformat()

        if not has_shioaji_credentials():
            return {
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": True,
                "remaining_daily_quota": max(0, INTRADAY_TICKS_DAILY_LIMIT - self._intraday_ticks_count),
                "items": [],
            }
        if self._intraday_ticks_count >= INTRADAY_TICKS_DAILY_LIMIT:
            kind = "ticks"
            raise ReadOnlyServiceError.rate_limit_exceeded(kind, INTRADAY_TICKS_DAILY_LIMIT)

        with self._api_lock, self._readonly_session() as (api, _acc):
            self._check_quota_guard(api)
            bc = api.contracts.get(code_u, region=_parse_region(reg_u), security_type=sj.SecurityType.Stock)
            if bc is None:
                return {
                    "region": reg_u,
                    "code": code_u,
                    "date": eff_date,
                    "offline": False,
                    "remaining_daily_quota": max(0, INTRADAY_TICKS_DAILY_LIMIT - self._intraday_ticks_count),
                    "items": [],
                }
            self._throttle()
            if params.last_cnt is not None and params.last_cnt > 0:
                ticks = api.ticks(
                    bc,
                    date=eff_date,
                    query_type=sj.TicksQueryType.LastCount,
                    last_cnt=params.last_cnt,
                )
            elif params.time_start and params.time_end:
                ticks = api.ticks(
                    bc,
                    date=eff_date,
                    query_type=sj.TicksQueryType.RangeTime,
                    time_start=params.time_start,
                    time_end=params.time_end,
                )
            else:
                ticks = api.ticks(bc, date=eff_date, query_type=sj.TicksQueryType.AllDay)
            self._intraday_ticks_count += 1
            self._record_usage(api)

            ts_list = list(getattr(ticks, "ts", []) or [])
            closes = list(getattr(ticks, "close", []) or [])
            volumes = list(getattr(ticks, "volume", []) or [])
            bids = list(getattr(ticks, "bid_price", []) or [])
            bid_vols = list(getattr(ticks, "bid_volume", []) or [])
            asks = list(getattr(ticks, "ask_price", []) or [])
            ask_vols = list(getattr(ticks, "ask_volume", []) or [])
            tick_types = list(getattr(ticks, "tick_type", []) or [])

            items = [
                {
                    "ts": int(ts_list[i]),
                    "close": float(closes[i]) if i < len(closes) else 0.0,
                    "volume": int(volumes[i]) if i < len(volumes) else 0,
                    "bid_price": float(bids[i]) if i < len(bids) else None,
                    "bid_volume": int(bid_vols[i]) if i < len(bid_vols) else None,
                    "ask_price": float(asks[i]) if i < len(asks) else None,
                    "ask_volume": int(ask_vols[i]) if i < len(ask_vols) else None,
                    "tick_type": int(tick_types[i]) if i < len(tick_types) else 0,
                }
                for i in range(min(len(ts_list), 5000))
            ]
            return {
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": False,
                "remaining_daily_quota": max(0, INTRADAY_TICKS_DAILY_LIMIT - self._intraday_ticks_count),
                "items": items,
            }

    def refresh_index_components(self, index_code: str = "IX0001") -> tuple[int, int]:
        """更新大盤成分股與 32 產業類股結構快照。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            res = self._sync_index_components_with_api(api, index_code)
            self._record_usage(api)
            return res

    def refresh_scanners(self, params: ScannerFetchParams) -> tuple[str, int]:
        """更新指定排行榜快照。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            res = self._sync_scanners_with_api(api, params)
            self._record_usage(api)
            return res

    def refresh_daily_quotes(self, date: str = "") -> int:
        """更新全市場每日行情。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            cnt = self._sync_daily_quotes_with_api(api, date)
            self._record_usage(api)
            return cnt

    def refresh_punish(self) -> int:
        """更新全市場處置股清單。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            cnt = self._sync_punish_with_api(api)
            self._record_usage(api)
            return cnt

    def refresh_notice(self) -> int:
        """更新全市場注意股清單。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            cnt = self._sync_notice_with_api(api)
            self._record_usage(api)
            return cnt

    def refresh_credit(self, codes: Sequence[str]) -> tuple[int, int]:
        """更新指定代碼之資券餘額與或有券源。"""
        with self._api_lock, self._readonly_session() as (api, _acc):
            res = self._sync_credit_with_api(api, codes)
            self._record_usage(api)
            return res

    def refresh_profit_loss_summary(self, begin_date: str = "", end_date: str = "") -> int:
        """更新官方已實現損益彙總。"""
        today = taipei_today()
        eff_end = end_date.strip() or today.isoformat()
        eff_begin = begin_date.strip() or (today - dt.timedelta(days=DEFAULT_SYNC_LOOKBACK_DAYS)).isoformat()
        with self._api_lock, self._readonly_session() as (api, acc):
            if acc is None or not acc.signed:
                raise ReadOnlyServiceError.unsigned_account()
            cnt = self._sync_profit_loss_summary_with_api(api, acc, begin_date=eff_begin, end_date=eff_end)
            self._record_usage(api)
            return cnt


class SyncJobManager:
    """管理背景增量同步任務、中止旗標與 SSE 進度推送。"""

    def __init__(self, service: ReadOnlyShioajiService) -> None:
        """初始化背景同步任務管理器。"""
        self._service = service
        self._lock = threading.RLock()
        self._jobs: dict[str, SyncJobState] = {}
        self._cancel_events: dict[str, threading.Event] = {}
        self._subscribers: dict[str, list[tuple[asyncio.AbstractEventLoop, asyncio.Queue[dict[str, Any]]]]] = {}

    def start_job(self, params: SyncRequestParams) -> str:
        """啟動背景同步工作並回傳 job_id。"""
        job_id = uuid.uuid4().hex[:12]
        cancel_ev = threading.Event()
        state = SyncJobState(
            job_id=job_id,
            status="running",
            message="準備啟動同步…",
            fraction=0.0,
            started_at=taipei_now().isoformat(timespec="seconds"),
        )
        with self._lock:
            self._jobs[job_id] = state
            self._cancel_events[job_id] = cancel_ev
            self._subscribers[job_id] = []

        def publish(event_name: str, payload: dict[str, Any]) -> None:
            with self._lock:
                subs = list(self._subscribers.get(job_id, []))
            for loop, queue in subs:
                if not loop.is_closed():
                    loop.call_soon_threadsafe(queue.put_nowait, {"event": event_name, "data": payload})

        def on_progress(message: str, fraction: float | None) -> None:
            with self._lock:
                state.message = message
                state.fraction = fraction
            publish("progress", {"job_id": job_id, "message": message, "fraction": fraction})

        def worker() -> None:
            try:
                report = self._service.run_incremental_sync(
                    params,
                    cancel_event=cancel_ev,
                    progress_cb=on_progress,
                )
                report_dict = asdict(report)
                with self._lock:
                    state.status = "cancelled" if report.cancelled else "done"
                    state.report = report_dict
                    state.finished_at = taipei_now().isoformat(timespec="seconds")
                    if not report.cancelled:
                        state.fraction = 1.0
                publish("done", {"job_id": job_id, "status": state.status, "report": report_dict})
            except (
                ReadOnlyServiceError,
                sj.ShioajiError,
                duckdb.Error,
                sqlite3.Error,
                OSError,
                ValueError,
                RuntimeError,
            ) as exc:
                safe_msg = sanitize_error_message(str(exc))
                with self._lock:
                    state.status = "error"
                    state.error = safe_msg
                    state.message = safe_msg
                    state.finished_at = taipei_now().isoformat(timespec="seconds")
                publish("error", {"job_id": job_id, "message": safe_msg})

        thread = threading.Thread(target=worker, name=f"dahow-sync-{job_id}", daemon=True)
        thread.start()
        return job_id

    def get_job(self, job_id: str) -> dict[str, Any] | None:
        """取得同步任務目前狀態。"""
        with self._lock:
            state = self._jobs.get(job_id)
            return asdict(state) if state is not None else None

    def cancel_job(self, job_id: str) -> bool:
        """觸發同步任務取消事件。"""
        with self._lock:
            ev = self._cancel_events.get(job_id)
            if ev is None:
                return False
            ev.set()
            return True

    def cancel_all(self) -> None:
        """伺服器關閉時中止所有進行中同步任務。"""
        with self._lock:
            for ev in self._cancel_events.values():
                ev.set()

    def subscribe(self, job_id: str, loop: asyncio.AbstractEventLoop) -> asyncio.Queue[dict[str, Any]] | None:
        """訂閱同步任務之 SSE 進度事件佇列。"""
        with self._lock:
            if job_id not in self._jobs:
                return None
            queue: asyncio.Queue[dict[str, Any]] = asyncio.Queue()
            state = self._jobs[job_id]
            self._subscribers.setdefault(job_id, []).append((loop, queue))
            if state.status in ("done", "cancelled"):
                done_payload = {"job_id": job_id, "status": state.status, "report": state.report}
                queue.put_nowait({"event": "done", "data": done_payload})
            elif state.status == "error":
                queue.put_nowait({"event": "error", "data": {"job_id": job_id, "message": state.error or ""}})
            else:
                prog_payload = {"job_id": job_id, "message": state.message, "fraction": state.fraction}
                queue.put_nowait({"event": "progress", "data": prog_payload})
            return queue

    def unsubscribe(self, job_id: str, queue: asyncio.Queue[dict[str, Any]]) -> None:
        """移除 SSE 進度事件佇列。"""
        with self._lock:
            subs = self._subscribers.get(job_id)
            if subs is None or not subs:
                return
            self._subscribers[job_id] = [(lp, q) for lp, q in subs if q is not queue]
