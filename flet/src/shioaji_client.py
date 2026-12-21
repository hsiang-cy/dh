"""Shioaji 唯讀同步用戶端：增量同步已實現損益、買入明細、目前持股與標的名稱到 SQLite。"""

from __future__ import annotations

import datetime as dt
import os
import threading
import time
from collections import Counter
from dataclasses import dataclass
from typing import Callable

import shioaji as sj

from storage import Storage

# 永豐金帳務 API 限制：5 秒上限 25 次，節流 0.25 秒（約 4 次/秒）保持禮貌與穩定
ACCOUNTING_SLEEP_SEC = 0.25


class Cancelled(Exception):
    """使用者中止同步。"""


@dataclass
class SyncReport:
    chunks_requested: int = 0
    chunks_skipped_cache: bool = False
    profit_loss_synced: int = 0
    details_fetched: int = 0
    details_skipped_cache: int = 0
    positions_synced: int = 0
    contracts_resolved: int = 0
    api_calls: int = 0
    cancelled: bool = False
    usage_mb: float | None = None
    usage_limit_mb: float | None = None


def _enum_str(v: object) -> str:
    return str(getattr(v, "value", v))


def _date_str(v: object) -> str:
    if isinstance(v, (dt.date, dt.datetime)):
        return v.isoformat()[:10]
    s = str(v or "").strip()
    if len(s) == 8 and s.isdigit():
        return f"{s[:4]}-{s[4:6]}-{s[6:8]}"
    return s[:10]


class ShioajiSyncClient:
    """唯讀模式的 Shioaji 資料同步器（僅查詢行情/帳務，絕不送出委託單）。"""

    def __init__(self) -> None:
        self.cancel_event = threading.Event()

    def _check_cancel(self) -> None:
        if self.cancel_event.is_set():
            raise Cancelled()

    def _polite_sleep(self) -> None:
        if self.cancel_event.wait(ACCOUNTING_SLEEP_SEC):
            raise Cancelled()

    def sync(
        self,
        storage: Storage,
        begin_date: str,
        end_date: str,
        *,
        fetch_details: bool = True,
        force: bool = False,
        include_positions: bool = True,
        progress_cb: Callable[[str, float | None], None] | None = None,
    ) -> SyncReport:
        self.cancel_event.clear()
        report = SyncReport()

        def emit(msg: str, frac: float | None = None) -> None:
            if progress_cb:
                progress_cb(msg, frac)

        chunks = storage.missing_date_ranges(
            begin_date,
            end_date,
            require_details=fetch_details,
            force=force,
        )
        report.chunks_requested = len(chunks)

        if not chunks and not include_positions:
            report.chunks_skipped_cache = True
            emit("此區間已全部快取於 SQLite，略過 API 連線", 1.0)
            return report

        api_key = os.environ.get("SJ_API_KEY", "").strip()
        secret_key = os.environ.get("SJ_SEC_KEY", "").strip()
        if not api_key or not secret_key:
            raise RuntimeError(
                "找不到 SJ_API_KEY / SJ_SEC_KEY 環境變數，請使用：\n"
                "uv run --env-file .env python src/app.py"
            )

        emit("連線至永豐金 Shioaji（唯讀模式）…", 0.05)
        api = sj.Shioaji(simulation=False)
        all_codes: set[str] = set()

        try:
            api.login(
                api_key=api_key,
                secret_key=secret_key,
                subscribe_trade=False,
            )
            acc = api.stock_account
            if not acc or not acc.signed:
                raise RuntimeError("帳號尚未通過正式環境審核（signed=False），無法查詢正式帳務。")

            self._check_cancel()

            # 1. 增量同步已實現損益區間
            if not chunks:
                report.chunks_skipped_cache = True
                emit("歷史已實現區間皆已快取，略過重複抓取…", 0.45)
            else:
                for idx, (c_start, c_end) in enumerate(chunks, start=1):
                    self._check_cancel()
                    base_frac = 0.1 + 0.55 * ((idx - 1) / max(1, len(chunks)))
                    emit(f"同步已實現損益 ({idx}/{len(chunks)})：{c_start} ~ {c_end}…", base_frac)

                    pl_items = api.list_profit_loss(acc, c_start, c_end, unit=sj.Unit.Share)
                    report.api_calls += 1
                    self._polite_sleep()

                    seen_counter: Counter[tuple] = Counter()
                    batch_dicts: list[dict[str, object]] = []
                    for item in pl_items:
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
                        batch_dicts.append(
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

                    db_refs = storage.upsert_profit_loss_batch(batch_dicts)
                    report.profit_loss_synced += len(batch_dicts)

                    # 同步逐筆買入明細（已抓過的直接跳過，節省 API 次數）
                    if fetch_details and pl_items:
                        total_in_chunk = len(pl_items)
                        for i, (raw_item, (pl_id, has_details)) in enumerate(zip(pl_items, db_refs), start=1):
                            self._check_cancel()
                            if has_details and not force:
                                report.details_skipped_cache += 1
                                continue
                            frac = base_frac + (0.55 / max(1, len(chunks))) * (i / total_in_chunk)
                            emit(
                                f"抓取買入明細 ({idx}/{len(chunks)})：{i}/{total_in_chunk}（{raw_item.code}）…",
                                frac,
                            )
                            raw_details = api.list_profit_loss_detail(
                                acc, detail_id=raw_item.id, unit=sj.Unit.Share
                            )
                            report.api_calls += 1
                            detail_dicts = [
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
                            ]
                            storage.replace_profit_loss_details(pl_id, detail_dicts)
                            report.details_fetched += 1
                            self._polite_sleep()

                    storage.record_sync_range(
                        c_start, c_end, len(batch_dicts), with_details=fetch_details
                    )

            # 2. 同步目前持股、逐筆買入明細、交割款與餘額
            if include_positions:
                self._check_cancel()
                emit("更新目前持股與逐筆買入明細…", 0.72)
                raw_positions = api.list_positions(acc, unit=sj.Unit.Share)
                report.api_calls += 1
                self._polite_sleep()

                pos_dicts: list[dict[str, object]] = []
                pos_detail_dicts: list[dict[str, object]] = []

                for i, pos in enumerate(raw_positions, start=1):
                    self._check_cancel()
                    code = str(pos.code).strip()
                    all_codes.add(code)
                    pos_dicts.append(
                        {
                            "code": code,
                            "cond": _enum_str(pos.cond),
                            "direction": _enum_str(pos.direction),
                            "quantity": int(pos.quantity),
                            "avg_price": float(pos.price),
                            "last_price": float(pos.last_price),
                            "pnl": float(pos.pnl),
                            "yd_quantity": int(pos.yd_quantity),
                        }
                    )
                    emit(f"更新持倉明細 ({i}/{len(raw_positions)})：{code}…", 0.75 + 0.12 * (i / max(1, len(raw_positions))))
                    raw_pd = api.list_position_detail(acc, detail_id=pos.id, unit=sj.Unit.Share)
                    report.api_calls += 1
                    for d in raw_pd:
                        pos_detail_dicts.append(
                            {
                                "code": str(d.code).strip(),
                                "buy_date": _date_str(d.date),
                                "quantity": int(d.quantity),
                                "cost": float(d.price),
                                "market_value": float(d.last_price),
                                "pnl": float(d.pnl),
                                "fee": float(d.fee),
                                "ex_dividends": float(getattr(d, "ex_dividends", 0) or 0),
                                "interest": float(getattr(d, "interest", 0) or 0),
                                "dseq": str(d.dseq or "").strip(),
                                "cond": _enum_str(d.cond),
                                "direction": _enum_str(d.direction),
                            }
                        )
                    self._polite_sleep()

                storage.replace_positions(pos_dicts, pos_detail_dicts)
                report.positions_synced = len(pos_dicts)

                # 交割款
                self._check_cancel()
                emit("更新交割款與帳戶餘額…", 0.90)
                raw_settlements = api.settlements(acc)
                report.api_calls += 1
                storage.replace_settlements(
                    [
                        {
                            "t_day": int(s.T),
                            "date": _date_str(s.date),
                            "amount": float(s.amount),
                        }
                        for s in raw_settlements
                    ]
                )
                self._polite_sleep()

                # 銀行帳戶餘額
                acc_balance: float | None = None
                bal_date = ""
                try:
                    bal = api.account_balance()
                    report.api_calls += 1
                    acc_balance = float(bal.acc_balance)
                    bal_date = str(bal.date)
                except Exception:
                    pass

                total_cost = sum(float(d["cost"]) for d in pos_detail_dicts)
                total_mv = sum(float(d["market_value"]) for d in pos_detail_dicts)
                total_unrealized = sum(float(p["pnl"]) for p in pos_dicts)
                total_ex_div = sum(float(d["ex_dividends"]) for d in pos_detail_dicts)
                storage.upsert_account_snapshot(
                    acc_balance=acc_balance,
                    total_cost=total_cost,
                    total_market_value=total_mv,
                    total_unrealized_pnl=total_unrealized,
                    total_ex_dividends=total_ex_div,
                )
                if acc_balance is not None:
                    storage.set_meta(last_balance=f"{acc_balance:.0f}", last_balance_date=bal_date)

            # 3. 補齊尚未快取的股票 / ETF 中文名稱
            missing_codes = storage.get_missing_contract_codes(all_codes)
            if missing_codes:
                emit(f"補齊 {len(missing_codes)} 檔標的中文名稱…", 0.94)
                contract_rows: list[dict[str, object]] = []
                for code in missing_codes:
                    self._check_cancel()
                    try:
                        bc = api.contracts.get(code)
                        if bc is not None:
                            info = api.contracts.info(bc)
                            if info is not None:
                                contract_rows.append(
                                    {
                                        "code": code,
                                        "name": str(getattr(info, "name", "") or code),
                                        "exchange": str(getattr(info, "exchange", "") or ""),
                                        "category": str(getattr(info, "category", "") or ""),
                                        "reference": float(info.reference) if getattr(info, "reference", None) is not None else None,
                                    }
                                )
                    except Exception:
                        continue
                storage.upsert_contracts(contract_rows)
                report.contracts_resolved = len(contract_rows)

            # 4. 記錄 API 流量使用狀態
            try:
                usage = api.usage()
                report.usage_mb = usage.bytes / (1024 * 1024)
                report.usage_limit_mb = usage.limit_bytes / (1024 * 1024)
                storage.set_meta(
                    last_usage_mb=f"{report.usage_mb:.2f}",
                    last_usage_limit_mb=f"{report.usage_limit_mb:.0f}",
                )
            except Exception:
                pass

            storage.set_meta(
                signed=str(acc.signed),
                last_sync_at=dt.datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
            )
            emit("同步完成！", 1.0)
            return report

        except Cancelled:
            report.cancelled = True
            emit("已中止同步（已完成的部分已保存至本地快取）", None)
            return report
        finally:
            try:
                api.logout()
            except Exception:
                pass
