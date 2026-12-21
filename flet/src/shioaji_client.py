"""Shioaji 1.8.1 唯讀同步與市場數據查詢用戶端（嚴格唯讀，絕不觸發任何下單或憑證操作）。"""

from __future__ import annotations

import contextlib
import datetime as dt
import logging
import math
import os
import threading
from collections import Counter
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import shioaji as sj

from shioaji_stream import ShioajiStreamManager, StreamError
from storage import (
    ContractCatalogRow,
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
    taipei_now,
    taipei_today,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Generator, Sequence

__all__ = [
    "SCANNER_TYPE_MAP",
    "ShioajiStreamManager",
    "ShioajiSyncClient",
    "StreamError",
    "SyncCancelledError",
    "SyncError",
    "SyncOptions",
    "SyncReport",
]

# 永豐金帳務 API 限制：5 秒上限 25 次，節流 0.25 秒（約 4 次/秒）保持禮貌與穩定
ACCOUNTING_SLEEP_SEC = 0.25
SNAPSHOT_BATCH_SIZE = 200
COMPACT_DATE_LEN = 8
TW_TRADING_LIMIT_START_MIN = 8 * 60 + 30
TW_TRADING_LIMIT_END_MIN = 15 * 60

SCANNER_TYPE_MAP: dict[str, sj.ScannerType] = {
    "ChangePercentRank": sj.ScannerType.ChangePercentRank,
    "ChangePriceRank": sj.ScannerType.ChangePriceRank,
    "DayRangeRank": sj.ScannerType.DayRangeRank,
    "VolumeRank": sj.ScannerType.VolumeRank,
    "AmountRank": sj.ScannerType.AmountRank,
    "TickCountRank": sj.ScannerType.TickCountRank,
}

logger = logging.getLogger(__name__)


class SyncCancelledError(Exception):
    """使用者中止同步。"""


class SyncError(RuntimeError):
    """Shioaji 同步設定或帳號狀態錯誤。"""

    @classmethod
    def missing_credentials(cls) -> SyncError:
        """建立缺少 API 金鑰環境變數的錯誤。"""
        return cls("找不到 SJ_API_KEY / SJ_SEC_KEY 環境變數，請使用：\nuv run --env-file .env python src/app.py")

    @classmethod
    def unsigned_account(cls) -> SyncError:
        """建立帳號尚未完成正式環境簽署的錯誤。"""
        return cls("帳號尚未通過正式環境審核（signed=False），無法查詢正式帳務。")

    @classmethod
    def invalid_scanner(cls, name: str) -> SyncError:
        """建立無效排行榜類型名稱的錯誤。"""
        return cls(f"不支援的排行榜類型：{name}")


@dataclass(frozen=True)
class SyncOptions:
    """單次同步的選項設定。"""

    fetch_details: bool = True
    force: bool = False
    include_positions: bool = True
    include_regulatory: bool = True
    include_index_components: bool = True
    include_trading_limits: bool = True


@dataclass
class SyncReport:
    """單次同步作業的結果統計。"""

    chunks_requested: int = 0
    chunks_skipped_cache: bool = False
    profit_loss_synced: int = 0
    details_fetched: int = 0
    details_skipped_cache: int = 0
    summaries_synced: int = 0
    positions_synced: int = 0
    trading_limits_synced: bool = False
    punish_synced: int = 0
    notice_synced: int = 0
    index_components_synced: int = 0
    contracts_resolved: int = 0
    api_calls: int = 0
    cancelled: bool = False
    usage_mb: float | None = None
    usage_limit_mb: float | None = None
    usage_connections: int | None = None


def _enum_str(v: object) -> str:
    if v is None:
        return ""
    if hasattr(v, "value"):
        return str(v.value)
    if hasattr(v, "name"):
        return str(v.name)
    return str(v)


def _date_str(v: object) -> str:
    if v is None:
        return ""
    if isinstance(v, (dt.date, dt.datetime)):
        return v.isoformat()[:10]
    s = str(v).strip()
    if len(s) == COMPACT_DATE_LEN and s.isdigit():
        return f"{s[:4]}-{s[4:6]}-{s[6:8]}"
    return s[:10]


def _opt_float(v: object) -> float | None:
    if v is None or v == "":
        return None
    try:
        num = float(str(v))
    except ValueError:
        return None
    return num if math.isfinite(num) else None


def _finite_float(v: float) -> float:
    num = float(v)
    return num if math.isfinite(num) else 0.0


def _resolve_region(region: str) -> sj.Region:
    return sj.Region.US if region.upper() == "US" else sj.Region.TW


def _resolve_sec_type(security_type: str) -> sj.SecurityType:
    st = security_type.upper()
    if st == "IND":
        return sj.SecurityType.Index
    if st == "FUT":
        return sj.SecurityType.Future
    if st == "OPT":
        return sj.SecurityType.Option
    return sj.SecurityType.Stock


def _is_tw_trading_limit_window() -> bool:
    now = taipei_now()
    if now.weekday() >= 5:  # noqa: PLR2004
        return False
    mins = now.hour * 60 + now.minute
    return TW_TRADING_LIMIT_START_MIN <= mins <= TW_TRADING_LIMIT_END_MIN


def _catalog_row_from_info(
    base: sj.BaseContract,
    info: sj.StockInfo | sj.UsStockInfo | sj.IndexInfo | sj.FuturesInfo | sj.OptionInfo | sj.WarrantInfo,
) -> ContractCatalogRow:
    region = _enum_str(base.region) or "TW"
    sec_type = _enum_str(base.security_type) or "STK"
    exchange = _enum_str(base.exchange)
    row: ContractCatalogRow = {
        "region": region,
        "security_type": sec_type,
        "code": str(base.code),
        "exchange": exchange,
        "name": str(getattr(info, "name", "") or base.code),
        "category": str(getattr(info, "category", "") or ""),
        "currency": _enum_str(getattr(info, "currency", None)) or ("USD" if region == "US" else "TWD"),
        "reference": _opt_float(getattr(info, "reference", None)),
        "limit_up": None,
        "limit_down": None,
        "day_trade": "",
        "margin_loan_ratio": None,
        "short_margin_ratio": None,
        "margin_shortable": 0,
        "sbl_shortable": 0,
        "disposition_level": 0,
        "attention_flag": 0,
        "etf_constituent": 0,
        "trading_suspended": 0,
        "industry_l1": "",
        "industry_l2": "",
        "fund_category": "",
        "fund_sponsor": "",
        "expense_ratio": None,
        "dividend_frequency": "",
        "update_date": _date_str(getattr(info, "update_date", None)),
    }
    if isinstance(info, sj.StockInfo):
        row["limit_up"] = info.limit_up
        row["limit_down"] = info.limit_down
        row["day_trade"] = _enum_str(info.day_trade)
        row["margin_loan_ratio"] = info.margin_loan_ratio
        row["short_margin_ratio"] = info.short_margin_ratio
        row["margin_shortable"] = int(bool(info.margin_shortable))
        row["sbl_shortable"] = int(bool(info.sbl_shortable))
        row["disposition_level"] = int(info.disposition_level or 0)
        row["attention_flag"] = int(bool(info.attention_flag))
        row["etf_constituent"] = int(bool(info.etf_constituent))
        row["trading_suspended"] = int(bool(info.trading_suspended))
    elif isinstance(info, sj.UsStockInfo):
        row["trading_suspended"] = int(bool(info.trading_suspended))
        row["industry_l1"] = _enum_str(info.industry_l1)
        row["industry_l2"] = _enum_str(info.industry_l2)
        row["fund_category"] = _enum_str(info.fund_category)
        row["fund_sponsor"] = str(info.fund_sponsor or "")
        row["expense_ratio"] = info.expense_ratio
        row["dividend_frequency"] = _enum_str(info.dividend_frequency)
    return row


def _snapshot_to_row(snap: sj.Snapshot | sj.UsSnapshot, security_type: str) -> MarketSnapshotRow:
    if isinstance(snap, sj.UsSnapshot):
        sec_str = "IND" if snap.security_type == sj.SecurityType.Index else "STK"
        return {
            "region": "US",
            "security_type": sec_str,
            "code": str(snap.code),
            "exchange": str(snap.exchange),
            "ts": int(snap.ts),
            "trade_date": _date_str(snap.trade_date),
            "session": _enum_str(getattr(snap, "session", "")),
            "open": float(snap.open),
            "high": float(snap.high),
            "low": float(snap.low),
            "close": float(snap.close),
            "reference": float(snap.reference),
            "change_price": float(snap.change_price),
            "change_rate": float(snap.change_rate),
            "change_type": _enum_str(snap.change_type),
            "average_price": float(snap.average_price),
            "volume": int(snap.volume),
            "total_volume": int(snap.total_volume),
            "amount": float(snap.amount),
            "total_amount": float(snap.total_amount),
            "yesterday_volume": float(snap.yesterday_volume) if snap.yesterday_volume is not None else None,
            "volume_ratio": snap.volume_ratio,
            "buy_price": snap.buy_price,
            "buy_volume": float(snap.buy_volume) if snap.buy_volume is not None else None,
            "sell_price": snap.sell_price,
            "sell_volume": float(snap.sell_volume) if snap.sell_volume is not None else None,
            "ext_close": snap.ext_close,
            "ext_high": snap.ext_high,
            "ext_low": snap.ext_low,
        }
    return {
        "region": "TW",
        "security_type": security_type,
        "code": str(snap.code),
        "exchange": str(snap.exchange),
        "ts": int(snap.ts),
        "trade_date": taipei_today().isoformat(),
        "session": "Regular",
        "open": float(snap.open),
        "high": float(snap.high),
        "low": float(snap.low),
        "close": float(snap.close),
        "reference": None,
        "change_price": float(snap.change_price),
        "change_rate": float(snap.change_rate),
        "change_type": _enum_str(snap.change_type),
        "average_price": float(snap.average_price),
        "volume": int(snap.volume),
        "total_volume": int(snap.total_volume),
        "amount": float(snap.amount),
        "total_amount": float(snap.total_amount),
        "yesterday_volume": float(snap.yesterday_volume),
        "volume_ratio": float(snap.volume_ratio),
        "buy_price": float(snap.buy_price),
        "buy_volume": float(snap.buy_volume),
        "sell_price": float(snap.sell_price),
        "sell_volume": float(snap.sell_volume),
        "ext_close": None,
        "ext_high": None,
        "ext_low": None,
    }


def _record_api_usage(api: sj.Shioaji, storage: Storage) -> tuple[float | None, float | None, int | None]:
    try:
        usage = api.usage()
    except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
        logger.debug("略過 API 流量查詢：%s", ex)
        return None, None, None
    used_mb = usage.bytes / (1024 * 1024)
    limit_mb = usage.limit_bytes / (1024 * 1024)
    conns = int(usage.connections)
    storage.set_meta(
        last_usage_mb=f"{used_mb:.2f}",
        last_usage_limit_mb=f"{limit_mb:.0f}",
        last_usage_connections=str(conns),
    )
    return used_mb, limit_mb, conns


def _sync_regulatory_with_api(api: sj.Shioaji, storage: Storage) -> tuple[int, int]:
    punish_data = api.punish()
    punish_rows: list[PunishRow] = [
        {
            "code": str(code).strip(),
            "start_date": _date_str(sd),
            "end_date": _date_str(ed),
            "announced_date": _date_str(ad),
            "interval": str(iv or ""),
            "unit_limit": ul,
            "total_limit": tl,
            "description": str(desc or ""),
        }
        for code, sd, ed, ad, iv, ul, tl, desc in zip(
            punish_data.code,
            punish_data.start_date,
            punish_data.end_date,
            punish_data.announced_date,
            punish_data.interval,
            punish_data.unit_limit,
            punish_data.total_limit,
            punish_data.description,
            strict=True,
        )
    ]
    storage.replace_regulatory_punish(punish_rows)

    notice_data = api.notice()
    notice_rows: list[NoticeRow] = [
        {
            "code": str(code).strip(),
            "announced_date": _date_str(ad),
            "close": cl,
            "reason": str(reason or ""),
        }
        for code, ad, cl, reason in zip(
            notice_data.code,
            notice_data.announced_date,
            notice_data.close,
            notice_data.reason,
            strict=True,
        )
    ]
    storage.replace_regulatory_notice(notice_rows)
    return len(punish_rows), len(notice_rows)


def _sync_index_components_with_api(
    api: sj.Shioaji,
    storage: Storage,
    index_codes: Sequence[str],
) -> tuple[int, int]:
    total_entries = 0
    total_groups = 0
    for idx_code in index_codes:
        bc = api.contracts.get(idx_code, region=sj.Region.TW, security_type=sj.SecurityType.Index)
        if bc is None:
            continue
        comp = api.index_components(bc)
        calc_at = comp.calculated_at.isoformat(timespec="seconds")
        entry_rows: list[IndexComponentRow] = [
            {
                "index_code": idx_code,
                "code": str(e.contract.code),
                "category": str(e.category),
                "price": float(e.price),
                "reference": float(e.reference),
                "price_chg": float(e.price_chg),
                "pct_chg": float(e.pct_chg),
                "points": float(e.points),
                "reference_weight_ppm": int(e.reference_weight_ppm),
                "total_amount": int(e.total_amount),
                "amount_share_bps": int(e.amount_share_bps),
                "trading_status": _enum_str(e.trading_status),
                "calculated_at": calc_at,
            }
            for e in comp.entries
        ]
        group_rows: list[IndexIndustryGroupRow] = [
            {
                "index_code": idx_code,
                "category": str(g.category),
                "name": str(g.name),
                "item_count": int(g.item_count),
                "equal_weight_pct_chg": float(g.equal_weight_pct_chg),
                "weighted_pct_chg": float(g.weighted_pct_chg),
                "points": float(g.points),
                "reference_weight_ppm": int(g.reference_weight_ppm),
                "total_amount": int(g.total_amount),
                "amount_share_bps": int(g.amount_share_bps),
                "advance_count": int(g.advance_count),
                "decline_count": int(g.decline_count),
                "unchanged_count": int(g.unchanged_count),
                "breadth_bps": int(g.breadth_bps),
                "calculated_at": calc_at,
            }
            for g in comp.groups
        ]
        storage.replace_index_components(idx_code, entry_rows, group_rows)
        total_entries += len(entry_rows)
        total_groups += len(group_rows)
    return total_entries, total_groups


class _SyncSession:
    """封裝單次 Shioaji 唯讀同步連線與狀態。"""

    def __init__(
        self,
        api: sj.Shioaji,
        acc: sj.Account,
        storage: Storage,
        *,
        cancel_event: threading.Event,
        emit: Callable[[str, float | None], None],
    ) -> None:
        self.api = api
        self.acc = acc
        self.storage = storage
        self.cancel_event = cancel_event
        self.emit = emit
        self.report = SyncReport()
        self.all_codes: set[str] = set()

    def check_cancel(self) -> None:
        if self.cancel_event.is_set():
            raise SyncCancelledError

    def polite_sleep(self) -> None:
        if self.cancel_event.wait(ACCOUNTING_SLEEP_SEC):
            raise SyncCancelledError

    def sync_profit_loss_chunks(
        self,
        chunks: list[tuple[str, str]],
        *,
        fetch_details: bool,
        force: bool,
    ) -> None:
        """增量同步指定日期區段的已實現損益、買入明細與官方損益彙總。"""
        if not chunks:
            self.report.chunks_skipped_cache = True
            self.emit("歷史已實現區間皆已快取，略過重複抓取…", 0.40)
            return

        total_chunks = max(1, len(chunks))
        for idx, (c_start, c_end) in enumerate(chunks, start=1):
            self.check_cancel()
            base_frac = 0.08 + 0.45 * ((idx - 1) / total_chunks)
            self.emit(f"同步已實現損益 ({idx}/{len(chunks)})：{c_start} ~ {c_end}…", base_frac)

            raw_items = self.api.list_profit_loss(self.acc, c_start, c_end, unit=sj.Unit.Share)
            self.report.api_calls += 1
            self.polite_sleep()

            stock_items = [item for item in raw_items if isinstance(item, sj.StockProfitLoss)]
            batch_rows = self._build_profit_loss_rows(stock_items)
            db_refs = self.storage.upsert_profit_loss_batch(batch_rows)
            self.report.profit_loss_synced += len(batch_rows)

            if fetch_details and stock_items:
                self._sync_chunk_details(
                    stock_items,
                    db_refs,
                    chunk_pos=(idx, total_chunks),
                    force=force,
                )

            self._sync_chunk_summary(c_start, c_end)
            self.storage.record_sync_range(c_start, c_end, len(batch_rows), with_details=fetch_details)

    def _sync_chunk_summary(self, c_start: str, c_end: str) -> None:
        self.check_cancel()
        try:
            summary = self.api.list_profit_loss_summary(self.acc, c_start, c_end)
            self.report.api_calls += 1
            self.polite_sleep()
        except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
            logger.debug("略過已實現損益彙總查詢（%s ~ %s）：%s", c_start, c_end, ex)
            return

        summary_rows: list[ProfitLossSummaryRow] = [
            {
                "begin_date": c_start,
                "end_date": c_end,
                "code": str(item.code).strip(),
                "cond": _enum_str(item.cond),
                "quantity": int(item.quantity),
                "entry_price": float(item.entry_price),
                "cover_price": float(item.cover_price),
                "entry_cost": float(item.entry_cost),
                "cover_cost": float(item.cover_cost),
                "buy_cost": float(item.buy_cost),
                "sell_cost": float(item.sell_cost),
                "pnl": float(item.pnl),
                "pnl_pct": float(item.pnl_pct),
            }
            for item in summary.profitloss_summary
            if isinstance(item, sj.StockProfitLossSummary)
        ]
        self.storage.replace_profit_loss_summaries(c_start, c_end, summary_rows)
        self.report.summaries_synced += len(summary_rows)

    def _build_profit_loss_rows(self, stock_items: list[sj.StockProfitLoss]) -> list[ProfitLossRow]:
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

            self.all_codes.add(code)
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

    def _sync_chunk_details(
        self,
        stock_items: list[sj.StockProfitLoss],
        db_refs: list[tuple[int, bool]],
        *,
        chunk_pos: tuple[int, int],
        force: bool,
    ) -> None:
        chunk_idx, total_chunks = chunk_pos
        base_frac = 0.08 + 0.45 * ((chunk_idx - 1) / total_chunks)
        chunk_span = 0.45 / total_chunks
        chunk_label = f"({chunk_idx}/{total_chunks})"
        total_in_chunk = len(stock_items)
        for i, (raw_item, (pl_id, has_details)) in enumerate(zip(stock_items, db_refs, strict=True), start=1):
            self.check_cancel()
            if has_details and not force:
                self.report.details_skipped_cache += 1
                continue
            frac = base_frac + chunk_span * (i / total_in_chunk)
            self.emit(f"抓取買入明細 {chunk_label}：{i}/{total_in_chunk}（{raw_item.code}）…", frac)
            raw_details = self.api.list_profit_loss_detail(self.acc, detail_id=raw_item.id, unit=sj.Unit.Share)
            self.report.api_calls += 1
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
            self.report.details_fetched += 1
            self.polite_sleep()

    def sync_positions_and_account(self, *, include_trading_limits: bool) -> None:
        """同步目前持股、逐筆買入明細、交割款、銀行餘額與盤中交易額度。"""
        self.check_cancel()
        self.emit("更新目前持股與逐筆買入明細…", 0.58)
        raw_positions = self.api.list_positions(self.acc, unit=sj.Unit.Share)
        self.report.api_calls += 1
        self.polite_sleep()

        stock_positions = [pos for pos in raw_positions if isinstance(pos, sj.StockPosition)]
        pos_rows: list[PositionRow] = []
        pos_detail_rows: list[PositionDetailRow] = []

        for i, pos in enumerate(stock_positions, start=1):
            self.check_cancel()
            code = str(pos.code).strip()
            self.all_codes.add(code)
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
            frac = 0.60 + 0.12 * (i / max(1, len(stock_positions)))
            self.emit(f"更新持倉明細 ({i}/{len(stock_positions)})：{code}…", frac)
            raw_pd = self.api.list_position_detail(self.acc, detail_id=pos.id, unit=sj.Unit.Share)
            self.report.api_calls += 1
            pos_detail_rows.extend(
                {
                    "code": str(d.code).strip(),
                    "buy_date": _date_str(d.date),
                    "quantity": int(d.quantity),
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
            self.polite_sleep()

        self.storage.replace_positions(pos_rows, pos_detail_rows)
        self.report.positions_synced = len(pos_rows)

        self.check_cancel()
        self.emit("更新交割款與帳戶餘額…", 0.74)
        raw_settlements = self.api.settlements(self.acc)
        self.report.api_calls += 1
        settlement_rows: list[SettlementRow] = [
            {"t_day": int(s.T), "date": _date_str(s.date), "amount": float(s.amount)}
            for s in raw_settlements
            if isinstance(s, sj.SettlementV1)
        ]
        self.storage.replace_settlements(settlement_rows)
        self.polite_sleep()

        acc_balance, bal_date = self._fetch_account_balance()
        self.storage.upsert_account_snapshot(
            acc_balance=acc_balance,
            total_cost=sum(d["cost"] for d in pos_detail_rows),
            total_market_value=sum(d["market_value"] for d in pos_detail_rows),
            total_unrealized_pnl=sum(p["pnl"] for p in pos_rows),
            total_ex_dividends=sum(d["ex_dividends"] for d in pos_detail_rows),
        )
        if acc_balance is not None:
            self.storage.set_meta(last_balance=f"{acc_balance:.0f}", last_balance_date=bal_date)

        if include_trading_limits and _is_tw_trading_limit_window():
            self._sync_trading_limits()

    def _sync_trading_limits(self) -> None:
        self.check_cancel()
        try:
            tl = self.api.trading_limits(self.acc)
            self.report.api_calls += 1
            self.polite_sleep()
        except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
            logger.debug("交易額度僅於交易日 08:30-15:00 提供，已略過：%s", ex)
            return
        row: TradingLimitsRow = {
            "snapshot_date": taipei_today().isoformat(),
            "trading_limit": int(tl.trading_limit),
            "trading_used": int(tl.trading_used),
            "trading_available": int(tl.trading_available),
            "margin_limit": int(tl.margin_limit),
            "margin_used": int(tl.margin_used),
            "margin_available": int(tl.margin_available),
            "short_limit": int(tl.short_limit),
            "short_used": int(tl.short_used),
            "short_available": int(tl.short_available),
        }
        self.storage.upsert_trading_limits(row)
        self.report.trading_limits_synced = True

    def _fetch_account_balance(self) -> tuple[float | None, str]:
        try:
            bal = self.api.account_balance()
            self.report.api_calls += 1
        except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
            logger.debug("略過銀行帳戶餘額查詢：%s", ex)
            return None, ""
        if isinstance(bal, sj.AccountBalance):
            return float(bal.acc_balance), str(bal.date)
        return None, ""

    def sync_regulatory(self) -> None:
        """同步全市場現行處置股與注意股。"""
        self.check_cancel()
        self.emit("更新全市場處置股與注意股…", 0.80)
        try:
            p_cnt, n_cnt = _sync_regulatory_with_api(self.api, self.storage)
            self.report.api_calls += 2
            self.report.punish_synced = p_cnt
            self.report.notice_synced = n_cnt
            self.polite_sleep()
        except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
            logger.debug("略過處置/注意股同步：%s", ex)

    def sync_index_components(self) -> None:
        """同步加權指數（IX0001）與櫃買指數（IX0043）成分股及產業類股結構。"""
        self.check_cancel()
        self.emit("更新大盤（IX0001 / IX0043）成分股與 32 產業結構…", 0.86)
        try:
            entries_cnt, _ = _sync_index_components_with_api(self.api, self.storage, ("IX0001", "IX0043"))
            self.report.api_calls += 2
            self.report.index_components_synced = entries_cnt
            self.polite_sleep()
        except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
            logger.debug("略過大盤結構同步：%s", ex)

    def resolve_missing_contracts(self) -> None:
        """補齊尚未快取的股票 / ETF 中文名稱與商品規格。"""
        missing_codes = self.storage.get_missing_contract_codes(self.all_codes)
        if not missing_codes:
            return
        self.emit(f"補齊 {len(missing_codes)} 檔標的中文名稱與規格…", 0.93)
        catalog_rows: list[ContractCatalogRow] = []
        for code in missing_codes:
            self.check_cancel()
            try:
                bc = self.api.contracts.get(code)
                if bc is None:
                    continue
                info = self.api.contracts.info(bc)
            except (sj.ShioajiError, OSError, ValueError, TypeError) as ex:
                logger.debug("略過標的 %s 名稱查詢：%s", code, ex)
                continue
            if info is not None:
                catalog_rows.append(_catalog_row_from_info(bc, info))
        self.storage.upsert_contract_catalog(catalog_rows)
        self.report.contracts_resolved = len(catalog_rows)

    def record_usage(self) -> None:
        """記錄當日 API 流量使用狀態。"""
        used_mb, limit_mb, conns = _record_api_usage(self.api, self.storage)
        self.report.usage_mb = used_mb
        self.report.usage_limit_mb = limit_mb
        self.report.usage_connections = conns


class ShioajiSyncClient:
    """唯讀模式的 Shioaji 資料同步與市場數據查詢器（UI 無關，絕不送出委託單）。"""

    def __init__(self) -> None:
        """初始化同步用戶端與取消事件旗標。"""
        self.cancel_event = threading.Event()

    @staticmethod
    @contextlib.contextmanager
    def _readonly_api() -> Generator[sj.Shioaji]:
        api_key = os.environ.get("SJ_API_KEY", "").strip()
        secret_key = os.environ.get("SJ_SEC_KEY", "").strip()
        if not api_key or not secret_key:
            raise SyncError.missing_credentials()
        api = sj.Shioaji(simulation=False)
        try:
            api.login(api_key=api_key, secret_key=secret_key, subscribe_trade=False)
            yield api
        finally:
            with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                api.logout()

    def sync(
        self,
        storage: Storage,
        begin_date: str,
        end_date: str,
        *,
        options: SyncOptions | None = None,
        progress_cb: Callable[[str, float | None], None] | None = None,
    ) -> SyncReport:
        """執行唯讀增量同步，將帳務、監理與大盤資料寫入本地 SQLite 快取。"""
        opts = options or SyncOptions()
        self.cancel_event.clear()

        def emit(msg: str, frac: float | None = None) -> None:
            if progress_cb is not None:
                progress_cb(msg, frac)

        chunks = storage.missing_date_ranges(
            begin_date,
            end_date,
            require_details=opts.fetch_details,
            force=opts.force,
        )

        nothing_to_fetch = (
            not chunks
            and not opts.include_positions
            and not opts.include_regulatory
            and not opts.include_index_components
        )
        if nothing_to_fetch:
            emit("此區間已全部快取於 SQLite，略過 API 連線", 1.0)
            return SyncReport(chunks_requested=0, chunks_skipped_cache=True)

        emit("連線至永豐金 Shioaji（唯讀模式）…", 0.04)
        report = SyncReport(chunks_requested=len(chunks))

        try:
            with self._readonly_api() as api:
                acc = api.stock_account
                if acc is None or not acc.signed:
                    raise SyncError.unsigned_account()

                session = _SyncSession(api, acc, storage, cancel_event=self.cancel_event, emit=emit)
                session.report.chunks_requested = len(chunks)
                report = session.report

                session.check_cancel()
                session.sync_profit_loss_chunks(chunks, fetch_details=opts.fetch_details, force=opts.force)
                if opts.include_positions:
                    session.sync_positions_and_account(include_trading_limits=opts.include_trading_limits)
                if opts.include_regulatory:
                    session.sync_regulatory()
                if opts.include_index_components:
                    session.sync_index_components()
                session.resolve_missing_contracts()
                session.record_usage()

                storage.set_meta(
                    signed=str(acc.signed),
                    last_sync_at=taipei_now().strftime("%Y-%m-%d %H:%M:%S"),
                )
                emit("同步完成！", 1.0)
        except SyncCancelledError:
            report.cancelled = True
            emit("已中止同步（已完成的部分已保存至本地快取）", None)
        return report

    # ---------------- 按需唯讀行情與數據查詢（Write-Through SQLite） ----------------
    def fetch_snapshots(
        self,
        storage: Storage,
        targets: Sequence[tuple[str, str, str]],
    ) -> list[MarketSnapshotRow]:
        """批次查詢台股、台股指數、美股與 NASDAQ 指數快照並寫入 SQLite。"""
        if not targets:
            return []
        rows_out: list[MarketSnapshotRow] = []
        catalog_rows: list[ContractCatalogRow] = []
        with self._readonly_api() as api:
            resolved: list[tuple[sj.BaseContract, str]] = []
            for region, sec_type, code in targets:
                reg = region.upper()
                st = sec_type.upper()
                bc = api.contracts.get(
                    code.strip().upper(),
                    region=_resolve_region(reg),
                    security_type=_resolve_sec_type(st),
                )
                if bc is None:
                    continue
                resolved.append((bc, st))
                with contextlib.suppress(sj.ShioajiError, OSError, ValueError, TypeError):
                    info = api.contracts.info(bc)
                    if info is not None:
                        catalog_rows.append(_catalog_row_from_info(bc, info))

            for start in range(0, len(resolved), SNAPSHOT_BATCH_SIZE):
                batch = resolved[start : start + SNAPSHOT_BATCH_SIZE]
                snaps = api.snapshots([bc for bc, _ in batch])
                for snap, (_, st) in zip(snaps, batch, strict=False):
                    rows_out.append(_snapshot_to_row(snap, st))
            _record_api_usage(api, storage)

        if catalog_rows:
            storage.upsert_contract_catalog(catalog_rows)
        storage.upsert_market_snapshots(rows_out)
        return rows_out

    def fetch_daily_quotes(self, storage: Storage, trade_date: str | None = None) -> dict[str, Any]:
        """抓取全市場每日行情（單次呼叫涵蓋 2,000+ 檔）並寫入 SQLite。"""
        req_date = dt.date.fromisoformat(trade_date) if (trade_date is not None and trade_date) else None
        with self._readonly_api() as api:
            dq = api.daily_quotes(date=req_date, exclude=True)
            _record_api_usage(api, storage)
        rows: list[DailyQuoteRow] = [
            {
                "trade_date": _date_str(d),
                "code": str(c).strip(),
                "open": _finite_float(o),
                "high": _finite_float(h),
                "low": _finite_float(lo),
                "close": _finite_float(cl),
                "volume": int(vol),
                "transactions": int(tx),
                "amount": int(amt),
            }
            for d, c, o, h, lo, cl, vol, tx, amt in zip(
                dq.Date,
                dq.Code,
                dq.Open,
                dq.High,
                dq.Low,
                dq.Close,
                dq.Volume,
                dq.Transaction,
                dq.Amount,
                strict=True,
            )
        ]
        storage.upsert_daily_quotes(rows)
        actual_date = rows[0]["trade_date"] if rows else (trade_date or "")
        return {"trade_date": actual_date, "count": len(rows)}

    def fetch_kbars(
        self,
        storage: Storage,
        code: str,
        date_range: tuple[str, str],
        *,
        region: str = "TW",
        security_type: str = "STK",
    ) -> dict[str, Any]:
        """抓取台股或美股 1 分歷史 K 棒並寫入 SQLite（供 DuckDB time_bucket 重採樣）。"""
        start_date, end_date = date_range
        reg = region.upper()
        st = security_type.upper()
        norm_code = code.strip().upper()
        with self._readonly_api() as api:
            bc = api.contracts.get(norm_code, region=_resolve_region(reg), security_type=_resolve_sec_type(st))
            if bc is None:
                return {"code": norm_code, "region": reg, "count": 0, "found": False}
            kb = api.kbars(bc, start=start_date, end=end_date)
            with contextlib.suppress(sj.ShioajiError, OSError, ValueError, TypeError):
                info = api.contracts.info(bc)
                if info is not None:
                    storage.upsert_contract_catalog([_catalog_row_from_info(bc, info)])
            _record_api_usage(api, storage)

        sessions = kb.Session if kb.Session and len(kb.Session) == len(kb.ts) else [0] * len(kb.ts)
        rows: list[KBarRow] = [
            {
                "region": reg,
                "code": norm_code,
                "ts": int(ts),
                "open": _finite_float(o),
                "high": _finite_float(h),
                "low": _finite_float(lo),
                "close": _finite_float(cl),
                "volume": int(vol),
                "amount": _finite_float(amt),
                "session": int(sess),
            }
            for ts, o, h, lo, cl, vol, amt, sess in zip(
                kb.ts,
                kb.Open,
                kb.High,
                kb.Low,
                kb.Close,
                kb.Volume,
                kb.Amount,
                sessions,
                strict=True,
            )
        ]
        storage.upsert_kbars(rows)
        return {"code": norm_code, "region": reg, "count": len(rows), "found": True}

    def fetch_ticks(
        self,
        storage: Storage,
        code: str,
        trade_date: str,
        *,
        region: str = "TW",
        last_cnt: int = 200,
    ) -> list[dict[str, Any]]:
        """按需查詢台股或美股單日逐筆成交明細（預設取最後 N 筆保護流量）。"""
        reg = region.upper()
        norm_code = code.strip().upper()
        with self._readonly_api() as api:
            bc = api.contracts.get(norm_code, region=_resolve_region(reg), security_type=sj.SecurityType.Stock)
            if bc is None:
                return []
            if reg == "US":
                raw = api.ticks(bc, date=trade_date)
            else:
                raw = api.ticks(bc, date=trade_date, query_type=sj.TicksQueryType.LastCount, last_cnt=last_cnt)
            _record_api_usage(api, storage)

        if isinstance(raw, sj.UsTicks):
            n = len(raw.ts)
            start_idx = max(0, n - last_cnt)
            return [
                {
                    "ts": int(raw.ts[i]),
                    "close": float(raw.close[i]),
                    "volume": int(raw.volume[i]),
                    "bid_price": raw.bid_price[i],
                    "ask_price": raw.ask_price[i],
                    "tick_type": int(raw.tick_type[i]),
                }
                for i in range(start_idx, n)
            ]
        return [
            {
                "ts": int(ts),
                "close": float(cl),
                "volume": int(vol),
                "bid_price": float(bp),
                "ask_price": float(ap),
                "tick_type": int(tt),
            }
            for ts, cl, vol, bp, ap, tt in zip(
                raw.ts,
                raw.close,
                raw.volume,
                raw.bid_price,
                raw.ask_price,
                raw.tick_type,
                strict=True,
            )
        ]

    def fetch_scanners(
        self,
        storage: Storage,
        scanner_type: str,
        *,
        date: str | None = None,
        descending: bool = True,
        count: int = 50,
    ) -> list[ScannerSnapshotRow]:
        """查詢 6 種市場排行榜（已修正 Shioaji ascending=True 實為降冪的語意陷阱）。"""
        enum_val = SCANNER_TYPE_MAP.get(scanner_type)
        if enum_val is None:
            raise SyncError.invalid_scanner(scanner_type)
        with self._readonly_api() as api:
            # 注意：Shioaji 官方 scanners(ascending=True) 實際排序為由大到小（降冪）
            items = api.scanners(enum_val, date=date, ascending=descending, count=count)
            _record_api_usage(api, storage)
        if not items:
            return []
        trade_date = _date_str(items[0].date) or (date or taipei_today().isoformat())
        rows: list[ScannerSnapshotRow] = [
            {
                "scanner_type": scanner_type,
                "trade_date": _date_str(item.date) or trade_date,
                "rank_pos": idx,
                "code": str(item.code).strip(),
                "name": str(item.name or item.code),
                "ts": int(item.ts),
                "open": float(item.open),
                "high": float(item.high),
                "low": float(item.low),
                "close": float(item.close),
                "price_range": float(item.price_range),
                "change_price": float(item.change_price),
                "average_price": float(item.average_price),
                "total_volume": int(item.total_volume),
                "total_amount": int(item.total_amount),
                "yesterday_volume": int(item.yesterday_volume),
                "volume_ratio": float(item.volume_ratio),
                "bid_volumes": int(item.bid_volumes),
                "ask_volumes": int(item.ask_volumes),
                "rank_value": float(item.rank_value),
            }
            for idx, item in enumerate(items, start=1)
        ]
        storage.replace_scanner_snapshot(scanner_type, trade_date, rows)
        return rows

    def fetch_regulatory(self, storage: Storage) -> dict[str, int]:
        """同步全市場現行處置股與注意股並寫入 SQLite。"""
        with self._readonly_api() as api:
            p_cnt, n_cnt = _sync_regulatory_with_api(api, storage)
            _record_api_usage(api, storage)
        return {"punish_count": p_cnt, "notice_count": n_cnt}

    def fetch_credit_and_short(self, storage: Storage, codes: Sequence[str]) -> dict[str, int]:
        """批次查詢台股資券餘額與或有券源並寫入 SQLite。"""
        unique_codes = sorted({c.strip().upper() for c in codes if c.strip()})
        if not unique_codes:
            return {"credit_count": 0, "short_count": 0}
        with self._readonly_api() as api:
            contracts = [
                bc
                for c in unique_codes
                if (bc := api.contracts.get(c, region=sj.Region.TW, security_type=sj.SecurityType.Stock)) is not None
            ]
            if not contracts:
                return {"credit_count": 0, "short_count": 0}
            credits_raw = api.credit_enquires(contracts)
            shorts_raw = api.short_stock_sources(contracts)
            _record_api_usage(api, storage)

        credit_rows: list[CreditEnquireRow] = [
            {
                "code": str(c.stock_id).strip(),
                "update_time": str(c.update_time or ""),
                "system": str(c.system or ""),
                "margin_unit": int(c.margin_unit),
                "short_unit": int(c.short_unit),
                "margin_loan_ratio": int(c.margin_loan_ratio),
                "short_margin_ratio": int(c.short_margin_ratio),
            }
            for c in credits_raw
        ]
        short_rows: list[ShortStockSourceRow] = [
            {
                "code": str(s.code).strip(),
                "short_stock_source": int(s.short_stock_source),
                "ts": int(s.ts),
            }
            for s in shorts_raw
        ]
        storage.upsert_credit_enquires(credit_rows)
        storage.upsert_short_stock_sources(short_rows)
        return {"credit_count": len(credit_rows), "short_count": len(short_rows)}

    def fetch_index_components(
        self,
        storage: Storage,
        index_codes: Sequence[str] = ("IX0001", "IX0043"),
    ) -> dict[str, int]:
        """抓取大盤指數成分股權重、點數貢獻與 32 產業類股結構並寫入 SQLite。"""
        with self._readonly_api() as api:
            entries_cnt, groups_cnt = _sync_index_components_with_api(api, storage, index_codes)
            _record_api_usage(api, storage)
        return {"entries_count": entries_cnt, "groups_count": groups_cnt}

    def fetch_contract_info(
        self,
        storage: Storage,
        code: str,
        *,
        region: str = "TW",
        security_type: str = "STK",
    ) -> ContractCatalogRow | None:
        """查詢單一商品完整規格（台股 StockInfo / 美股 UsStockInfo / 指數 IndexInfo）並快取。"""
        reg = region.upper()
        st = security_type.upper()
        norm_code = code.strip().upper()
        with self._readonly_api() as api:
            bc = api.contracts.get(norm_code, region=_resolve_region(reg), security_type=_resolve_sec_type(st))
            if bc is None:
                return None
            info = api.contracts.info(bc)
            _record_api_usage(api, storage)
            if info is None:
                return None
            row = _catalog_row_from_info(bc, info)
        storage.upsert_contract_catalog([row])
        return row

    def search_contracts(
        self,
        storage: Storage,
        query: str,
        *,
        region: str = "TW",
        security_type: str = "STK",
        limit: int = 30,
    ) -> list[dict[str, Any]]:
        """依代碼前綴搜尋 Shioaji Contracts V2 並回傳精簡結果清單。"""
        kw = query.strip().upper()
        reg = region.upper()
        st = security_type.upper()
        with self._readonly_api() as api:
            items = api.contracts.list(_resolve_sec_type(st), region=_resolve_region(reg))
            matched = [bc for bc in items if not kw or kw in bc.code.upper()][:limit]
            out: list[dict[str, Any]] = []
            catalog_rows: list[ContractCatalogRow] = []
            for bc in matched:
                info = api.contracts.info(bc)
                if info is not None:
                    row = _catalog_row_from_info(bc, info)
                    catalog_rows.append(row)
                    out.append(dict(row))
                else:
                    out.append({"region": reg, "security_type": st, "code": bc.code, "name": bc.code})
            _record_api_usage(api, storage)
        if catalog_rows:
            storage.upsert_contract_catalog(catalog_rows)
        return out

    def fetch_usage(self, storage: Storage) -> dict[str, Any]:
        """查詢目前 Shioaji 當日流量與連線數並更新 SQLite meta。"""
        with self._readonly_api() as api:
            used_mb, limit_mb, conns = _record_api_usage(api, storage)
        return {"usage_mb": used_mb, "usage_limit_mb": limit_mb, "connections": conns}
