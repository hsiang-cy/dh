"""零流量 Shioaji 即時行情與市場異動訊號串流中樞（嚴控 ≤ 200 訂閱與乾淨退訂／登出）。"""

from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import os
import threading
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import shioaji as sj

from dahow_backend.config import has_shioaji_credentials, sanitize_error_message, taipei_now

if TYPE_CHECKING:
    from dahow_backend.schemas import StreamSubscriptionRequest
    from dahow_backend.storage import Storage

MAX_ACTIVE_SUBSCRIPTIONS = 200
_CLIENT_QUEUE_MAXSIZE = 500

ScannerObj = sj.StreamScanner | sj.LimitScanner | sj.PriceMoveScanner | sj.VolumeScanner

logger = logging.getLogger(__name__)


class SubscriptionLimitError(ValueError):
    """超過單一 Shioaji 連線 200 個即時訂閱上限。"""

    def __init__(self, requested: int) -> None:
        """建立訂閱數超限錯誤訊息。"""
        super().__init__(f"即時訂閱總數不可超過 {MAX_ACTIVE_SUBSCRIPTIONS} 個（本次請求 {requested} 個）。")


@dataclass(frozen=True)
class _ContractSubKey:
    kind: str
    region: str
    security_type: str
    code: str


@dataclass(frozen=True)
class _ScannerSubKey:
    scanner_name: str
    exchange: str


def _json_primitive(val: object) -> object:
    if isinstance(val, (str, int, float, bool)) or val is None:
        return val
    if isinstance(val, list):
        return [_json_primitive(x) for x in val]
    if isinstance(val, dict):
        return {str(k): _json_primitive(v) for k, v in val.items()}
    return str(getattr(val, "value", val))


def _serialize_quote_obj(obj: object) -> dict[str, Any]:
    """安全序列化 Shioaji 行情回呼物件（優先使用 .dict() / .to_dict() 避開 __dict__ 棄用警告）。"""
    for method_name in ("dict", "to_dict"):
        fn = getattr(obj, method_name, None)
        if callable(fn):
            raw = fn()
            if isinstance(raw, dict):
                return {str(k): _json_primitive(v) for k, v in raw.items()}
    return {"repr": str(obj)}


def _resolve_scanner_obj(name: str) -> ScannerObj | None:
    normalized = name.strip().lower()
    mapping: dict[str, ScannerObj] = {
        "bid_near_limit_up": sj.LimitScanner.bid_near_limit_up(),
        "bid_touch_limit_up": sj.LimitScanner.bid_touch_limit_up(),
        "limit_up_unlocked": sj.LimitScanner.limit_up_unlocked(),
        "ask_near_limit_down": sj.LimitScanner.ask_near_limit_down(),
        "ask_touch_limit_down": sj.LimitScanner.ask_touch_limit_down(),
        "limit_down_unlocked": sj.LimitScanner.limit_down_unlocked(),
        "trade_surge": sj.PriceMoveScanner.trade_surge(),
        "trade_drop": sj.PriceMoveScanner.trade_drop(),
        "bid_surge": sj.PriceMoveScanner.bid_surge(),
        "ask_drop": sj.PriceMoveScanner.ask_drop(),
        "volume_burst": sj.VolumeScanner.burst(),
        "simtrade": sj.StreamScanner.Simtrade,
        "suspend": sj.StreamScanner.Suspend,
    }
    return mapping.get(normalized)


def _parse_region(region: str) -> sj.Region:
    return {"TW": sj.Region.TW, "US": sj.Region.US}.get(region.upper(), sj.Region.TW)


def _parse_sec(sec: str) -> sj.SecurityType:
    return {"STK": sj.SecurityType.Stock, "IND": sj.SecurityType.Index}.get(sec.upper(), sj.SecurityType.Stock)


def _scanner_op(api: sj.Shioaji, sc_obj: ScannerObj, exchange: str, *, subscribe: bool) -> None:
    if exchange.upper() == "OTC":
        if subscribe:
            api.subscribe_scanner(
                sc_obj,
                region=sj.Region.TW,
                security_type=sj.SecurityType.Stock,
                exchange=sj.Exchange.OTC,
            )
        else:
            api.unsubscribe_scanner(
                sc_obj,
                region=sj.Region.TW,
                security_type=sj.SecurityType.Stock,
                exchange=sj.Exchange.OTC,
            )
    elif subscribe:
        api.subscribe_scanner(
            sc_obj,
            region=sj.Region.TW,
            security_type=sj.SecurityType.Stock,
            exchange=sj.Exchange.TSE,
        )
    else:
        api.unsubscribe_scanner(
            sc_obj,
            region=sj.Region.TW,
            security_type=sj.SecurityType.Stock,
            exchange=sj.Exchange.TSE,
        )


def _build_desired_sets(req: StreamSubscriptionRequest) -> tuple[set[_ContractSubKey], set[_ScannerSubKey]]:
    desired_contracts: set[_ContractSubKey] = set()
    for t in req.ticks:
        desired_contracts.add(_ContractSubKey("tick", t.region.upper(), t.security_type.upper(), t.code.upper()))
    for t in req.bidasks:
        desired_contracts.add(_ContractSubKey("bidask", t.region.upper(), t.security_type.upper(), t.code.upper()))
    for t in req.odd_lots:
        desired_contracts.add(_ContractSubKey("odd_tick", "TW", "STK", t.code.upper()))
    for t in req.kbars:
        desired_contracts.add(_ContractSubKey("kbar", t.region.upper(), t.security_type.upper(), t.code.upper()))
    if req.index_streams:
        for idx_code in req.index_codes or ["IX0001"]:
            norm = idx_code.strip().upper()
            desired_contracts.add(_ContractSubKey("calc_index", "TW", "IND", norm))
            desired_contracts.add(_ContractSubKey("index_contrib", "TW", "IND", norm))
            desired_contracts.add(_ContractSubKey("industry_contrib", "TW", "IND", norm))

    desired_scanners: set[_ScannerSubKey] = {
        _ScannerSubKey(sc.strip().lower(), ex.strip().upper())
        for sc in req.scanner_signals
        for ex in (req.scanner_exchanges or ["TSE"])
    }
    return desired_contracts, desired_scanners


class QuoteStreamHub:
    """管理單一唯讀 Shioaji 串流連線、零流量訂閱與多前端 SSE 廣播。"""

    def __init__(self, storage: Storage) -> None:
        """初始化串流中樞（啟動時不建立連線，維持零 API 呼叫）。"""
        self._storage = storage
        self._lock = threading.RLock()
        self._api: sj.Shioaji | None = None
        self._connected = False
        self._contract_subs: dict[_ContractSubKey, Any] = {}
        self._scanner_subs: dict[_ScannerSubKey, ScannerObj] = {}
        self._adhoc_refs: dict[_ContractSubKey, int] = {}
        self._clients: list[tuple[asyncio.AbstractEventLoop, asyncio.Queue[dict[str, Any]]]] = []

    @property
    def is_connected(self) -> bool:
        """目前是否已建立唯讀串流連線。"""
        with self._lock:
            return self._connected

    @property
    def active_subscription_count(self) -> int:
        """目前活躍的即時訂閱總數。"""
        with self._lock:
            return len(self._contract_subs) + len(self._scanner_subs)

    def get_state(self) -> dict[str, Any]:
        """回傳目前串流連線與訂閱摘要。"""
        with self._lock:
            return {
                "connected": self._connected,
                "offline_mode": not has_shioaji_credentials(),
                "active_count": len(self._contract_subs) + len(self._scanner_subs),
                "max_subscriptions": MAX_ACTIVE_SUBSCRIPTIONS,
                "contracts": [
                    {
                        "kind": k.kind,
                        "region": k.region,
                        "security_type": k.security_type,
                        "code": k.code,
                    }
                    for k in sorted(self._contract_subs, key=lambda x: (x.kind, x.region, x.code))
                ],
                "scanners": [
                    {"scanner": k.scanner_name, "exchange": k.exchange}
                    for k in sorted(self._scanner_subs, key=lambda x: (x.scanner_name, x.exchange))
                ],
            }

    def register_client(self, loop: asyncio.AbstractEventLoop) -> asyncio.Queue[dict[str, Any]]:
        """註冊一位 SSE 接收端並回傳其事件佇列。"""
        queue: asyncio.Queue[dict[str, Any]] = asyncio.Queue(maxsize=_CLIENT_QUEUE_MAXSIZE)
        with self._lock:
            self._clients.append((loop, queue))
        return queue

    def unregister_client(self, queue: asyncio.Queue[dict[str, Any]]) -> None:
        """移除已斷線之 SSE 接收端。"""
        with self._lock:
            self._clients = [(lp, q) for lp, q in self._clients if q is not queue]

    def _broadcast(self, event_type: str, data: dict[str, Any]) -> None:
        with self._lock:
            clients = list(self._clients)
        msg = {"event": event_type, "data": data}
        for loop, queue in clients:
            if loop.is_closed():
                continue

            def _put(q: asyncio.Queue[dict[str, Any]] = queue, m: dict[str, Any] = msg) -> None:
                if q.full():
                    with contextlib.suppress(asyncio.QueueEmpty):
                        q.get_nowait()
                with contextlib.suppress(asyncio.QueueFull):
                    q.put_nowait(m)

            loop.call_soon_threadsafe(_put)

    def _ensure_connected_locked(self) -> sj.Shioaji | None:
        if self._api is not None and self._connected:
            return self._api
        api_key = os.environ.get("SJ_API_KEY", "").strip()
        secret_key = os.environ.get("SJ_SEC_KEY", "").strip()
        if not api_key or not secret_key:
            return None

        api = sj.Shioaji(simulation=False)
        try:
            api.login(
                api_key=api_key,
                secret_key=secret_key,
                subscribe_trade=False,
            )
            self._register_quote_callbacks(api)
            self._register_index_and_scanner_callbacks(api)
            self._api = api
            self._connected = True
        except (sj.ShioajiError, OSError, RuntimeError) as exc:
            logger.warning("即時串流連線失敗（將維持離線模式）：%s", sanitize_error_message(str(exc)))
            with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                api.logout()
            self._api = None
            self._connected = False
            return None
        else:
            return api

    def _register_quote_callbacks(self, api: sj.Shioaji) -> None:
        def on_tick_tw(tick: object) -> None:
            payload = _serialize_quote_obj(tick)
            payload.setdefault("region", "TW")
            event_type = "odd_tick" if payload.get("intraday_odd") else "tick"
            self._broadcast(event_type, payload)

        def on_bidask_tw(bidask: object) -> None:
            payload = _serialize_quote_obj(bidask)
            payload.setdefault("region", "TW")
            self._broadcast("bidask", payload)

        def on_kbar(kbar: object) -> None:
            self._broadcast("kbar_1m", _serialize_quote_obj(kbar))

        def on_tick_us(tick: object) -> None:
            payload = _serialize_quote_obj(tick)
            payload["region"] = "US"
            self._broadcast("us_tick", payload)

        def on_bidask_us(bidask: object) -> None:
            payload = _serialize_quote_obj(bidask)
            payload["region"] = "US"
            self._broadcast("bidask", payload)

        def on_halt_us(halt: object) -> None:
            payload = _serialize_quote_obj(halt)
            payload["region"] = "US"
            self._broadcast("us_halt", payload)

        api.set_on_tick_stk_v1_callback(on_tick_tw)
        api.set_on_bidask_stk_v1_callback(on_bidask_tw)
        api.set_on_kbar_callback(on_kbar)
        api.set_on_tick_stk_us_v1_callback(on_tick_us)
        api.set_on_bidask_stk_us_v1_callback(on_bidask_us)
        api.set_on_halt_stk_us_v1_callback(on_halt_us)

    def _register_index_and_scanner_callbacks(self, api: sj.Shioaji) -> None:
        def on_calc_idx(idx: object) -> None:
            self._broadcast("calc_index", _serialize_quote_obj(idx))

        def on_idx_contrib(contrib: object) -> None:
            self._broadcast("index_contrib", _serialize_quote_obj(contrib))

        def on_ind_contrib(contrib: object) -> None:
            self._broadcast("industry_contrib", _serialize_quote_obj(contrib))

        def on_scanner(event: object) -> None:
            payload = _serialize_quote_obj(event)
            self._broadcast("scanner_signal", payload)
            with contextlib.suppress(OSError, ValueError, TypeError):
                close_raw = payload.get("close")
                pct_raw = payload.get("pct_chg")
                vol_raw = payload.get("volume")
                self._storage.append_stream_signal(
                    {
                        "received_at": taipei_now().isoformat(timespec="seconds"),
                        "scanner_id": str(payload.get("scanner_id") or payload.get("scanner") or "signal"),
                        "exchange": str(payload.get("exchange") or ""),
                        "code": str(payload.get("code") or ""),
                        "close": float(close_raw) if isinstance(close_raw, (int, float)) else None,
                        "pct_chg": float(pct_raw) if isinstance(pct_raw, (int, float)) else None,
                        "volume": int(vol_raw) if isinstance(vol_raw, (int, float)) else None,
                        "extra_json": json.dumps(payload, ensure_ascii=False),
                    }
                )

        def on_session_down() -> None:
            with self._lock:
                self._connected = False
            self._broadcast("status", {"connected": False, "message": "Shioaji 串流連線中斷"})

        api.set_on_calculated_index_callback(on_calc_idx)
        api.set_on_index_contribution_callback(on_idx_contrib)
        api.set_on_industry_contribution_callback(on_ind_contrib)
        api.set_on_scanner_callback(on_scanner)
        api.set_session_down_callback(on_session_down)

    def _subscribe_contract_locked(self, api: sj.Shioaji, key: _ContractSubKey) -> bool:
        if key in self._contract_subs:
            return True
        bc = api.contracts.get(
            key.code,
            region=_parse_region(key.region),
            security_type=_parse_sec(key.security_type),
        )
        if bc is None:
            return False
        if key.kind == "tick":
            api.subscribe(bc, quote_type=sj.QuoteType.Tick, intraday_odd=False)
        elif key.kind == "odd_tick":
            api.subscribe(bc, quote_type=sj.QuoteType.Tick, intraday_odd=True)
        elif key.kind == "bidask":
            api.subscribe(bc, quote_type=sj.QuoteType.BidAsk, intraday_odd=False)
        elif key.kind == "kbar":
            api.subscribe(bc, quote_type=sj.QuoteType.KBar)
        elif key.kind == "calc_index":
            api.subscribe(bc, quote_type=sj.QuoteType.CalculatedIndex)
        elif key.kind == "index_contrib":
            api.subscribe(bc, quote_type=sj.QuoteType.IndexContribution, ranking=sj.ContributionRanking.Top10)
        elif key.kind == "industry_contrib":
            api.subscribe(bc, quote_type=sj.QuoteType.IndustryContribution)
        else:
            return False
        self._contract_subs[key] = bc
        return True

    def _unsubscribe_contract_locked(self, api: sj.Shioaji, key: _ContractSubKey) -> None:
        bc = self._contract_subs.pop(key, None)
        if bc is None:
            return
        with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
            if key.kind == "tick":
                api.unsubscribe(bc, quote_type=sj.QuoteType.Tick, intraday_odd=False)
            elif key.kind == "odd_tick":
                api.unsubscribe(bc, quote_type=sj.QuoteType.Tick, intraday_odd=True)
            elif key.kind == "bidask":
                api.unsubscribe(bc, quote_type=sj.QuoteType.BidAsk, intraday_odd=False)
            elif key.kind == "kbar":
                api.unsubscribe(bc, quote_type=sj.QuoteType.KBar)
            elif key.kind == "calc_index":
                api.unsubscribe(bc, quote_type=sj.QuoteType.CalculatedIndex)
            elif key.kind == "index_contrib":
                api.unsubscribe(bc, quote_type=sj.QuoteType.IndexContribution, ranking=sj.ContributionRanking.Top10)
            elif key.kind == "industry_contrib":
                api.unsubscribe(bc, quote_type=sj.QuoteType.IndustryContribution)

    def _reconcile_contracts_locked(self, api: sj.Shioaji, desired: set[_ContractSubKey]) -> None:
        for old_key in list(self._contract_subs):
            if old_key not in desired and self._adhoc_refs.get(old_key, 0) <= 0:
                self._unsubscribe_contract_locked(api, old_key)
        for new_key in desired:
            if new_key not in self._contract_subs:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    self._subscribe_contract_locked(api, new_key)

    def _reconcile_scanners_locked(self, api: sj.Shioaji, desired: set[_ScannerSubKey]) -> None:
        for old_sc in list(self._scanner_subs):
            if old_sc not in desired:
                sc_obj = self._scanner_subs.pop(old_sc)
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    _scanner_op(api, sc_obj, old_sc.exchange, subscribe=False)
        for new_sc in desired:
            if new_sc in self._scanner_subs:
                continue
            sc_obj = _resolve_scanner_obj(new_sc.scanner_name)
            if sc_obj is not None:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    _scanner_op(api, sc_obj, new_sc.exchange, subscribe=True)
                    self._scanner_subs[new_sc] = sc_obj

    def apply_subscriptions(self, req: StreamSubscriptionRequest) -> dict[str, Any]:
        """依請求同步訂閱與退訂差集，嚴格遵守 200 個訂閱上限。"""
        desired_contracts, desired_scanners = _build_desired_sets(req)
        total_requested = len(desired_contracts) + len(desired_scanners)
        if total_requested > MAX_ACTIVE_SUBSCRIPTIONS:
            raise SubscriptionLimitError(total_requested)

        with self._lock:
            if total_requested == 0:
                self.unsubscribe_all()
                return self.get_state()

            api = self._ensure_connected_locked()
            if api is None:
                return {
                    **self.get_state(),
                    "warning": "目前為離線模式（未設定 Shioaji 唯讀金鑰），無法啟動即時訂閱。",
                }

            self._reconcile_contracts_locked(api, desired_contracts)
            self._reconcile_scanners_locked(api, desired_scanners)
            return self.get_state()

    def acquire_adhoc_quotes(
        self,
        codes: list[str],
        *,
        region: str = "TW",
        security_type: str = "STK",
        quote_type: str = "tick",
        intraday_odd: bool = False,
    ) -> list[_ContractSubKey]:
        """供 `/api/stream/quotes` 連線期間自動訂閱指定標的（斷線時自動退訂）。"""
        kind = "odd_tick" if intraday_odd else quote_type.lower()
        if kind not in {"tick", "bidask", "odd_tick", "kbar"}:
            kind = "tick"
        keys = [
            _ContractSubKey(kind, region.upper(), security_type.upper(), c.strip().upper()) for c in codes if c.strip()
        ]
        if not keys:
            return []
        with self._lock:
            api = self._ensure_connected_locked()
            acquired: list[_ContractSubKey] = []
            for key in keys:
                if len(self._contract_subs) + len(self._scanner_subs) >= MAX_ACTIVE_SUBSCRIPTIONS and (
                    key not in self._contract_subs
                ):
                    break
                if api is not None:
                    with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                        if self._subscribe_contract_locked(api, key):
                            self._adhoc_refs[key] = self._adhoc_refs.get(key, 0) + 1
                            acquired.append(key)
            return acquired

    def release_adhoc_quotes(self, keys: list[_ContractSubKey]) -> None:
        """於 `/api/stream/quotes` SSE 斷線時釋放引用並退訂不再使用的標的。"""
        if not keys:
            return
        with self._lock:
            for key in keys:
                cnt = self._adhoc_refs.get(key, 0) - 1
                if cnt <= 0:
                    self._adhoc_refs.pop(key, None)
                    if self._api is not None and self._connected:
                        self._unsubscribe_contract_locked(self._api, key)
                else:
                    self._adhoc_refs[key] = cnt

    def unsubscribe_all(self) -> None:
        """取消全部活躍訂閱。"""
        with self._lock:
            if self._api is not None and self._connected:
                for key in list(self._contract_subs):
                    self._unsubscribe_contract_locked(self._api, key)
                for sc_key, sc_obj in list(self._scanner_subs.items()):
                    with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                        _scanner_op(self._api, sc_obj, sc_key.exchange, subscribe=False)
            self._contract_subs.clear()
            self._scanner_subs.clear()
            self._adhoc_refs.clear()

    def shutdown(self) -> None:
        """乾淨退訂全部主題並呼叫 `api.logout()` 釋放 Shioaji 連線。"""
        with self._lock:
            self.unsubscribe_all()
            if self._api is not None:
                with contextlib.suppress(sj.ShioajiError, OSError, RuntimeError):
                    self._api.logout()
                self._api = None
            self._connected = False
