"""Shioaji 1.8.1 唯讀即時串流管理員（零查詢流量推播：台美股報價、五檔、即時 1m K 棒、大盤結構與異動訊號）。"""

from __future__ import annotations

import contextlib
import json
import logging
import os
import threading
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import shioaji as sj

from storage import Storage, StreamSignalRow, taipei_now

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

MAX_STREAM_TOPICS = 200
logger = logging.getLogger(__name__)


class StreamError(RuntimeError):
    """即時串流連線或設定錯誤。"""

    @classmethod
    def missing_credentials(cls) -> StreamError:
        """建立缺少 API 金鑰環境變數的錯誤。"""
        return cls("找不到 SJ_API_KEY / SJ_SEC_KEY 環境變數，無法啟動即時行情串流。")

    @classmethod
    def topic_limit_exceeded(cls, limit: int) -> StreamError:
        """建立超過單一連線訂閱主題上限的錯誤。"""
        return cls(f"訂閱主題數已達上限（{limit}），請先減少自選股或關閉其他訂閱。")


@dataclass(frozen=True)
class _ActiveTopic:
    contract: sj.BaseContract
    quote_type: sj.QuoteType
    intraday_odd: bool = False
    ranking: sj.ContributionRanking | None = None


@dataclass(frozen=True)
class _ActiveScanner:
    scanner: sj.LimitScanner | sj.PriceMoveScanner | sj.VolumeScanner | sj.StreamScanner
    exchange: sj.Exchange


def _safe_float(val: object) -> float | None:
    if val is None or val == "":
        return None
    try:
        return float(str(val))
    except ValueError:
        return None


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


class ShioajiStreamManager:
    """單一唯讀連線的 Shioaji 即時推播管理員（絕不啟用下單或委託回報）。"""

    def __init__(self, storage: Storage | None = None) -> None:
        """初始化串流管理員（不自動連線）。"""
        self._storage = storage
        self._lock = threading.RLock()
        self._api: sj.Shioaji | None = None
        self._on_event: Callable[[dict[str, Any]], None] | None = None
        self._topics: list[_ActiveTopic] = []
        self._scanners: list[_ActiveScanner] = []
        self._us_halt_subscribed = False

    @property
    def is_running(self) -> bool:
        """目前即時串流連線是否啟用中。"""
        with self._lock:
            return self._api is not None

    @property
    def topic_count(self) -> int:
        """目前已訂閱的總主題數（上限 200）。"""
        with self._lock:
            return len(self._topics) + len(self._scanners) + (1 if self._us_halt_subscribed else 0)

    def start(self, on_event: Callable[[dict[str, Any]], None]) -> None:
        """建立唯讀即時連線（subscribe_trade=False）並註冊推播回呼。"""
        with self._lock:
            if self._api is not None:
                self._on_event = on_event
                return

            api_key = os.environ.get("SJ_API_KEY", "").strip()
            secret_key = os.environ.get("SJ_SEC_KEY", "").strip()
            if not api_key or not secret_key:
                raise StreamError.missing_credentials()

            api = sj.Shioaji(simulation=False)
            api.login(api_key=api_key, secret_key=secret_key, subscribe_trade=False)
            self._api = api
            self._on_event = on_event
            self._register_callbacks(api)

    def stop(self) -> None:
        """退訂所有活躍主題並登出連線。"""
        with self._lock:
            api = self._api
            self._api = None
            topics = list(self._topics)
            scanners = list(self._scanners)
            us_halt = self._us_halt_subscribed
            self._topics.clear()
            self._scanners.clear()
            self._us_halt_subscribed = False

        if api is None:
            return

        try:
            for t in topics:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    api.unsubscribe(
                        t.contract,
                        t.quote_type,
                        intraday_odd=t.intraday_odd,
                        ranking=t.ranking,
                    )
            for sc in scanners:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    if sc.exchange in (sj.Exchange.TSE, sj.Exchange.OTC):
                        api.unsubscribe_scanner(
                            sc.scanner,
                            region=sj.Region.TW,
                            security_type=sj.SecurityType.Stock,
                            exchange=sc.exchange,
                        )
            if us_halt:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    api.unsubscribe_halt_stk_us()
        finally:
            with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                api.logout()

    def _emit(self, payload: dict[str, Any]) -> None:
        cb = self._on_event
        if cb is not None:
            try:
                cb(payload)
            except (RuntimeError, ValueError, TypeError) as ex:
                logger.debug("即時串流回呼處理略過：%s", ex)

    def _register_callbacks(self, api: sj.Shioaji) -> None:
        api.set_on_tick_stk_v1_callback(self._handle_tw_tick)
        api.set_on_bidask_stk_v1_callback(self._handle_tw_bidask)
        api.set_on_quote_idx_v1_callback(self._handle_idx_quote)
        api.set_on_tick_stk_us_v1_callback(self._handle_us_tick)
        api.set_on_bidask_stk_us_v1_callback(self._handle_us_bidask)
        api.set_on_halt_stk_us_v1_callback(self._handle_us_halt)
        api.set_on_kbar_callback(self._handle_kbar)
        api.set_on_calculated_index_callback(self._handle_calc_index)
        api.set_on_index_contribution_callback(self._handle_index_contrib)
        api.set_on_industry_contribution_callback(self._handle_industry_contrib)
        api.set_on_scanner_callback(self._handle_scanner_event)

    def _ensure_capacity(self, additional: int) -> None:
        if self.topic_count + additional > MAX_STREAM_TOPICS:
            raise StreamError.topic_limit_exceeded(MAX_STREAM_TOPICS)

    def subscribe_watchlist(
        self,
        items: Sequence[tuple[str, str, str]],
        *,
        intraday_odd: bool = False,
        include_bidask: bool = True,
    ) -> int:
        """訂閱自選股清單之零流量即時行情（支援 TW 整股/零股/指數、US 股票與暫停通知）。"""
        with self._lock:
            api = self._api
            if api is None:
                return 0
            subscribed = 0
            has_us = False
            for region, sec_type, code in items:
                reg = region.upper()
                st = sec_type.upper()
                contract = api.contracts.get(
                    code.strip().upper(),
                    region=_resolve_region(reg),
                    security_type=_resolve_sec_type(st),
                )
                if contract is None:
                    continue
                subscribed += self._subscribe_single_item(
                    api,
                    contract,
                    market=(reg, st),
                    intraday_odd=intraday_odd,
                    include_bidask=include_bidask,
                )
                if reg == "US" and st == "STK":
                    has_us = True
            if has_us and not self._us_halt_subscribed:
                self._ensure_capacity(1)
                api.subscribe_halt_stk_us()
                self._us_halt_subscribed = True
                subscribed += 1
            return subscribed

    def _subscribe_single_item(
        self,
        api: sj.Shioaji,
        contract: sj.BaseContract,
        *,
        market: tuple[str, str],
        intraday_odd: bool,
        include_bidask: bool,
    ) -> int:
        reg, st = market
        added = 0
        if st == "IND":
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.Quote))
            return 1
        if reg == "TW":
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.Tick, intraday_odd=intraday_odd))
            added += 1
            if include_bidask:
                self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.BidAsk, intraday_odd=intraday_odd))
                added += 1
            return added
        if reg == "US":
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.Tick))
            added += 1
            if include_bidask:
                self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.BidAsk))
                added += 1
        return added

    def _add_topic(self, api: sj.Shioaji, topic: _ActiveTopic) -> None:
        if topic in self._topics:
            return
        self._ensure_capacity(1)
        api.subscribe(
            topic.contract,
            topic.quote_type,
            intraday_odd=topic.intraday_odd,
            ranking=topic.ranking,
        )
        self._topics.append(topic)

    def subscribe_kbar(self, code: str) -> bool:
        """訂閱台股即時 1 分 K 棒推播（零流量）。"""
        with self._lock:
            api = self._api
            if api is None:
                return False
            contract = api.contracts.get(code.strip().upper(), region=sj.Region.TW, security_type=sj.SecurityType.Stock)
            if contract is None:
                return False
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.KBar))
            return True

    def subscribe_index_pulse(self, index_code: str = "IX0001") -> int:
        """訂閱台股自算即時指數、前 10 大成分點數貢獻與產業貢獻（零流量）。"""
        with self._lock:
            api = self._api
            if api is None:
                return 0
            contract = api.contracts.get(index_code, region=sj.Region.TW, security_type=sj.SecurityType.Index)
            if contract is None:
                return 0
            before = len(self._topics)
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.CalculatedIndex))
            self._add_topic(
                api,
                _ActiveTopic(contract, sj.QuoteType.IndexContribution, ranking=sj.ContributionRanking.Top10),
            )
            self._add_topic(api, _ActiveTopic(contract, sj.QuoteType.IndustryContribution))
            return len(self._topics) - before

    def subscribe_market_scanners(self) -> int:
        """訂閱全市場 TSE/OTC 漲跌停、急拉急殺與爆量即時異動訊號（零流量）。"""
        presets: tuple[sj.LimitScanner | sj.PriceMoveScanner | sj.VolumeScanner, ...] = (
            sj.LimitScanner.bid_touch_limit_up(),
            sj.LimitScanner.ask_touch_limit_down(),
            sj.PriceMoveScanner.trade_surge(),
            sj.PriceMoveScanner.trade_drop(),
            sj.VolumeScanner.burst(),
        )
        with self._lock:
            api = self._api
            if api is None:
                return 0
            added = 0
            for exchange in (sj.Exchange.TSE, sj.Exchange.OTC):
                for preset in presets:
                    entry = _ActiveScanner(preset, exchange)
                    if entry in self._scanners:
                        continue
                    self._ensure_capacity(1)
                    api.subscribe_scanner(
                        preset,
                        region=sj.Region.TW,
                        security_type=sj.SecurityType.Stock,
                        exchange=exchange,
                    )
                    self._scanners.append(entry)
                    added += 1
            return added

    # ---------------- 回呼轉換為 JSON 可序列化字典 ----------------
    def _handle_tw_tick(self, tick: sj.TickSTKv1) -> None:
        self._emit(
            {
                "kind": "tw_tick",
                "region": "TW",
                "security_type": "STK",
                "code": tick.code,
                "exchange": str(tick.exchange.value),
                "time": str(tick.time),
                "close": _safe_float(tick.close),
                "price_chg": _safe_float(tick.price_chg),
                "pct_chg": float(tick.pct_chg),
                "volume": int(tick.volume),
                "total_volume": int(tick.total_volume),
                "intraday_odd": bool(tick.intraday_odd),
                "simtrade": bool(tick.simtrade),
            }
        )

    def _handle_tw_bidask(self, ba: sj.BidAskSTKv1) -> None:
        self._emit(
            {
                "kind": "tw_bidask",
                "region": "TW",
                "security_type": "STK",
                "code": ba.code,
                "time": str(ba.time),
                "bid_price": [_safe_float(p) for p in ba.bid_price],
                "bid_volume": [int(v) for v in ba.bid_volume],
                "ask_price": [_safe_float(p) for p in ba.ask_price],
                "ask_volume": [int(v) for v in ba.ask_volume],
                "intraday_odd": bool(ba.intraday_odd),
            }
        )

    def _handle_idx_quote(self, q: sj.QuoteIdxV1) -> None:
        close_val = _safe_float(q.close)
        ref_val = _safe_float(q.reference)
        chg = (close_val - ref_val) if (close_val is not None and ref_val is not None) else None
        pct = (100.0 * chg / ref_val) if (chg is not None and ref_val is not None and ref_val != 0.0) else None
        self._emit(
            {
                "kind": "idx_quote",
                "region": "US" if str(q.exchange.value) == "NASDAQ" else "TW",
                "security_type": "IND",
                "code": q.code,
                "time": str(q.time),
                "close": close_val,
                "price_chg": chg,
                "pct_chg": pct,
                "raise_count": q.raise_count,
                "fall_count": q.fall_count,
                "limit_up_count": q.limit_up_count,
                "limit_down_count": q.limit_down_count,
            }
        )

    def _handle_us_tick(self, tick: sj.UsTick) -> None:
        self._emit(
            {
                "kind": "us_tick",
                "region": "US",
                "security_type": "STK",
                "code": tick.code,
                "exchange": str(tick.exchange.value),
                "close": float(tick.close) if tick.close is not None else _safe_float(tick.price),
                "price_chg": float(tick.price_chg) if tick.price_chg is not None else None,
                "pct_chg": float(tick.pct_chg) if tick.pct_chg is not None else None,
                "volume": int(tick.volume),
                "total_volume": int(tick.total_volume),
                "session": tick.session.name,
                "odd_lot": bool(tick.odd_lot),
            }
        )

    def _handle_us_bidask(self, ba: sj.UsBidAsk) -> None:
        self._emit(
            {
                "kind": "us_bidask",
                "region": "US",
                "security_type": "STK",
                "code": ba.code,
                "bid_price": [float(p) for p in ba.bid_price],
                "bid_volume": [int(v) for v in ba.bid_volume],
                "ask_price": [float(p) for p in ba.ask_price],
                "ask_volume": [int(v) for v in ba.ask_volume],
                "session": ba.session.name,
            }
        )

    def _handle_us_halt(self, halt: sj.UsHalt) -> None:
        self._emit(
            {
                "kind": "us_halt",
                "scope": halt.scope.name,
                "exchange": halt.exchange,
                "code": halt.code,
                "is_halted": bool(halt.is_halted),
                "halt_reason": int(halt.halt_reason),
            }
        )

    def _handle_kbar(self, bar: sj.KBar) -> None:
        self._emit(
            {
                "kind": "kbar",
                "code": bar.code,
                "date": bar.date,
                "time": bar.time,
                "open": float(bar.open),
                "high": float(bar.high),
                "low": float(bar.low),
                "close": float(bar.close),
                "volume": int(bar.volume),
                "amount": int(bar.amount),
            }
        )

    def _handle_calc_index(self, idx: sj.CalculatedIndex) -> None:
        self._emit(
            {
                "kind": "calculated_index",
                "code": idx.code,
                "time": idx.time,
                "close": float(idx.close),
                "price_chg": float(idx.price_chg),
                "pct_chg": float(idx.pct_chg),
                "total_amount": int(idx.total_amount),
            }
        )

    def _handle_index_contrib(self, contrib: sj.IndexContribution) -> None:
        self._emit(
            {
                "kind": "index_contribution",
                "code": contrib.code,
                "time": contrib.time,
                "entries": [{"code": e.code, "points": float(e.points)} for e in contrib.entries],
            }
        )

    def _handle_industry_contrib(self, contrib: sj.IndustryContribution) -> None:
        self._emit(
            {
                "kind": "industry_contribution",
                "code": contrib.code,
                "time": contrib.time,
                "index_close": float(contrib.index_close),
                "index_price_chg": float(contrib.index_price_chg),
                "entries": [{"category": e.category, "points": float(e.points)} for e in contrib.entries],
            }
        )

    def _handle_scanner_event(self, event: sj.ScannerQuoteEvent | sj.ScannerSignalEvent | sj.ScannerGapEvent) -> None:
        now_str = taipei_now().strftime("%Y-%m-%d %H:%M:%S")
        if isinstance(event, sj.ScannerSignalEvent):
            q = event.quote
            code = str(getattr(q, "code", ""))
            close_val = _safe_float(getattr(q, "close", None))
            pct_val = _safe_float(getattr(q, "diff_rate", None))
            vol_val = int(getattr(q, "volume", 0) or 0)
            extra_dict = event.extra.to_dict()
            signal_row: StreamSignalRow = {
                "received_at": now_str,
                "scanner_id": event.scanner.id,
                "exchange": str(event.exchange.value),
                "code": code,
                "close": close_val,
                "pct_chg": pct_val,
                "volume": vol_val,
                "extra_json": json.dumps(extra_dict, default=str, ensure_ascii=False),
            }
            if self._storage is not None:
                with contextlib.suppress(OSError, RuntimeError, ValueError):
                    self._storage.append_stream_signal(signal_row)
            self._emit({"kind": "scanner_signal", **signal_row})
        elif isinstance(event, sj.ScannerGapEvent):
            self._emit(
                {
                    "kind": "scanner_gap",
                    "received_at": now_str,
                    "dropped_count": int(event.dropped_count),
                    "first_time": event.first_time,
                    "last_time": event.last_time,
                }
            )
