"""SQLite WAL 本地快取儲存層：支援既有 9 張核心表與 12 張擴充表（零破壞向下相容）。"""

from __future__ import annotations

import datetime as dt
import sqlite3
import threading
from pathlib import Path
from typing import TYPE_CHECKING, TypedDict

from dahow_backend.config import resolve_default_db_path, taipei_now, taipei_today

if TYPE_CHECKING:
    from collections.abc import Iterable, Sequence

# Shioaji list_profit_loss 單次查詢上限為 12 個月，保守以 360 天切段
MAX_CHUNK_DAYS = 360


class InvalidDateRangeError(ValueError):
    """日期區間不合法。"""

    def __init__(self) -> None:
        """初始化日期區間錯誤訊息。"""
        super().__init__("起始日期不可晚於結束日期")


class WatchlistNotFoundError(LookupError):
    """找不到指定的本地自選股群組。"""

    def __init__(self, watchlist_id: int) -> None:
        """建立查無自選股群組錯誤。"""
        super().__init__(f"找不到自選股群組：{watchlist_id}")


class DuplicateWatchlistNameError(ValueError):
    """自選股群組名稱重複。"""

    def __init__(self, name: str) -> None:
        """建立自選股群組名稱重複錯誤。"""
        super().__init__(f"自選股群組名稱已存在：{name}")


class CacheStats(TypedDict):
    """本地 SQLite 快取統計摘要。"""

    profit_loss_count: int
    profit_loss_detail_count: int
    min_date: str
    max_date: str
    positions_count: int
    position_details_count: int
    contracts_count: int
    catalog_count: int
    snapshots_count: int
    daily_quotes_count: int
    kbars_count: int
    punish_count: int
    notice_count: int
    index_components_count: int
    watchlists_count: int
    last_sync_at: str
    last_balance: str
    last_balance_date: str
    last_usage_mb: str
    last_usage_limit_mb: str
    last_usage_connections: str
    signed: str
    db_path: str


class ContractRow(TypedDict):
    """舊版台股標的名稱與參考價資料列（維持向下相容）。"""

    code: str
    name: str
    exchange: str
    category: str
    reference: float | None


class ContractCatalogRow(TypedDict):
    """跨市場商品主檔資料列（TW / US 股票與指數）。"""

    region: str
    security_type: str
    code: str
    exchange: str
    name: str
    category: str
    currency: str
    reference: float | None
    limit_up: float | None
    limit_down: float | None
    day_trade: str
    margin_loan_ratio: float | None
    short_margin_ratio: float | None
    margin_shortable: int
    sbl_shortable: int
    disposition_level: int
    attention_flag: int
    etf_constituent: int
    trading_suspended: int
    industry_l1: str
    industry_l2: str
    fund_category: str
    fund_sponsor: str
    expense_ratio: float | None
    dividend_frequency: str
    update_date: str


class ProfitLossRow(TypedDict):
    """已實現損益主紀錄資料列。"""

    dedup_key: str
    date: str
    code: str
    quantity: int
    price: float
    pnl: float
    pr_ratio: float
    cond: str
    dseq: str
    seqno: str


class ProfitLossDetailRow(TypedDict):
    """已實現損益對應買入明細資料列。"""

    buy_date: str
    code: str
    quantity: int
    buy_price: float
    cost: float
    fee: float
    tax: float
    ex_dividend_amt: float
    interest: float
    dseq: str
    trade_type: str
    cond: str


class ProfitLossSummaryRow(TypedDict):
    """官方已實現損益彙總資料列（pnl_pct 統一為百分比）。"""

    begin_date: str
    end_date: str
    code: str
    cond: str
    quantity: int
    entry_price: float
    cover_price: float
    entry_cost: float
    cover_cost: float
    buy_cost: float
    sell_cost: float
    pnl: float
    pnl_pct: float


class PositionRow(TypedDict):
    """目前持股彙總資料列。"""

    code: str
    cond: str
    direction: str
    quantity: int
    avg_price: float
    last_price: float
    pnl: float
    yd_quantity: int


class PositionDetailRow(TypedDict):
    """目前持股逐筆買入明細資料列。"""

    code: str
    buy_date: str
    quantity: int
    cost: float
    market_value: float
    pnl: float
    fee: float
    ex_dividends: float
    interest: float
    dseq: str
    cond: str
    direction: str


class SettlementRow(TypedDict):
    """近期交割款資料列。"""

    t_day: int
    date: str
    amount: float


class TradingLimitsRow(TypedDict):
    """交易額度快照資料列（僅交易日 08:30-15:00 可查詢）。"""

    snapshot_date: str
    trading_limit: int
    trading_used: int
    trading_available: int
    margin_limit: int
    margin_used: int
    margin_available: int
    short_limit: int
    short_used: int
    short_available: int


class MarketSnapshotRow(TypedDict):
    """市場快照快取資料列（TW Snapshot 與 US UsSnapshot 統一結構）。"""

    region: str
    security_type: str
    code: str
    exchange: str
    ts: int
    trade_date: str
    session: str
    open: float | None
    high: float | None
    low: float | None
    close: float | None
    reference: float | None
    change_price: float | None
    change_rate: float | None
    change_type: str
    average_price: float | None
    volume: int | None
    total_volume: int | None
    amount: float | None
    total_amount: float | None
    yesterday_volume: float | None
    volume_ratio: float | None
    buy_price: float | None
    buy_volume: float | None
    sell_price: float | None
    sell_volume: float | None
    ext_close: float | None
    ext_high: float | None
    ext_low: float | None


class DailyQuoteRow(TypedDict):
    """全市場每日行情資料列。"""

    trade_date: str
    code: str
    open: float
    high: float
    low: float
    close: float
    volume: int
    transactions: int
    amount: int


class KBarRow(TypedDict):
    """歷史 1 分 K 棒資料列。"""

    region: str
    code: str
    ts: int
    open: float
    high: float
    low: float
    close: float
    volume: int
    amount: float
    session: int


class PunishRow(TypedDict):
    """處置股監理資料列。"""

    code: str
    start_date: str
    end_date: str
    announced_date: str
    interval: str
    unit_limit: float | None
    total_limit: float | None
    description: str


class NoticeRow(TypedDict):
    """注意股監理資料列。"""

    code: str
    announced_date: str
    close: float | None
    reason: str


class CreditEnquireRow(TypedDict):
    """資券餘額查詢資料列。"""

    code: str
    update_time: str
    system: str
    margin_unit: int
    short_unit: int
    margin_loan_ratio: int
    short_margin_ratio: int


class ShortStockSourceRow(TypedDict):
    """或有券源查詢資料列。"""

    code: str
    short_stock_source: int
    ts: int


class ScannerSnapshotRow(TypedDict):
    """排行榜快照資料列（6 種 ScannerType）。"""

    scanner_type: str
    trade_date: str
    rank_pos: int
    code: str
    name: str
    ts: int
    open: float | None
    high: float | None
    low: float | None
    close: float | None
    price_range: float | None
    change_price: float | None
    average_price: float | None
    total_volume: int | None
    total_amount: int | None
    yesterday_volume: int | None
    volume_ratio: float | None
    bid_volumes: int | None
    ask_volumes: int | None
    rank_value: float | None


class IndexComponentRow(TypedDict):
    """大盤成分股結構快照資料列。"""

    index_code: str
    code: str
    category: str
    price: float | None
    reference: float | None
    price_chg: float | None
    pct_chg: float | None
    points: float | None
    reference_weight_ppm: int | None
    total_amount: int | None
    amount_share_bps: int | None
    trading_status: str
    calculated_at: str


class IndexIndustryGroupRow(TypedDict):
    """大盤產業類股結構快照資料列。"""

    index_code: str
    category: str
    name: str
    item_count: int
    equal_weight_pct_chg: float | None
    weighted_pct_chg: float | None
    points: float | None
    reference_weight_ppm: int | None
    total_amount: int | None
    amount_share_bps: int | None
    advance_count: int
    decline_count: int
    unchanged_count: int
    breadth_bps: int
    calculated_at: str


class StreamSignalRow(TypedDict):
    """即時市場訊號紀錄資料列。"""

    received_at: str
    scanner_id: str
    exchange: str
    code: str
    close: float | None
    pct_chg: float | None
    volume: int | None
    extra_json: str


class WatchlistRow(TypedDict):
    """本地自選股群組資料列。"""

    id: int
    name: str
    sort_order: int
    item_count: int


class WatchlistItemRow(TypedDict):
    """本地自選股項目資料列。"""

    watchlist_id: int
    region: str
    security_type: str
    code: str
    note: str
    sort_order: int
    added_at: str


def _parse_date(s: str) -> dt.date:
    return dt.date.fromisoformat(s)


def _split_chunk(start: dt.date, end: dt.date, max_days: int = MAX_CHUNK_DAYS) -> list[tuple[str, str]]:
    chunks: list[tuple[str, str]] = []
    cur = start
    while cur <= end:
        nxt = min(end, cur + dt.timedelta(days=max_days - 1))
        chunks.append((cur.isoformat(), nxt.isoformat()))
        cur = nxt + dt.timedelta(days=1)
    return chunks


def _subtract_intervals(
    target: tuple[dt.date, dt.date],
    covered: list[tuple[dt.date, dt.date]],
) -> list[tuple[dt.date, dt.date]]:
    """從 target 區間中扣除已覆蓋的日期區間（含端點），回傳尚未涵蓋的缺口。"""
    if not covered:
        return [target]
    merged: list[tuple[dt.date, dt.date]] = []
    for s, e in sorted(covered):
        if not merged or s > merged[-1][1] + dt.timedelta(days=1):
            merged.append((s, e))
        else:
            merged[-1] = (merged[-1][0], max(merged[-1][1], e))

    gaps: list[tuple[dt.date, dt.date]] = []
    cur, end = target
    for s, e in merged:
        if e < cur:
            continue
        if s > end:
            break
        if s > cur:
            gaps.append((cur, min(end, s - dt.timedelta(days=1))))
        cur = max(cur, e + dt.timedelta(days=1))
        if cur > end:
            break
    if cur <= end:
        gaps.append((cur, end))
    return gaps


_CORE_SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_ranges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    begin_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    record_count INTEGER NOT NULL DEFAULT 0,
    with_details INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS contracts (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    exchange TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    reference REAL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS profit_loss (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key TEXT NOT NULL UNIQUE,
    date TEXT NOT NULL,
    code TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    price REAL NOT NULL,
    pnl REAL NOT NULL,
    pr_ratio REAL NOT NULL,
    cond TEXT NOT NULL,
    dseq TEXT NOT NULL,
    seqno TEXT NOT NULL,
    details_fetched INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pl_date ON profit_loss(date);
CREATE INDEX IF NOT EXISTS idx_pl_code ON profit_loss(code);

CREATE TABLE IF NOT EXISTS profit_loss_details (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    pl_id INTEGER NOT NULL REFERENCES profit_loss(id) ON DELETE CASCADE,
    buy_date TEXT NOT NULL,
    code TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    buy_price REAL NOT NULL,
    cost REAL NOT NULL,
    fee REAL NOT NULL,
    tax REAL NOT NULL,
    ex_dividend_amt REAL NOT NULL,
    interest REAL NOT NULL,
    dseq TEXT NOT NULL,
    trade_type TEXT NOT NULL,
    cond TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pld_pl_id ON profit_loss_details(pl_id);
CREATE INDEX IF NOT EXISTS idx_pld_buy_date ON profit_loss_details(buy_date);

CREATE TABLE IF NOT EXISTS positions (
    code TEXT NOT NULL,
    cond TEXT NOT NULL,
    direction TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    avg_price REAL NOT NULL,
    last_price REAL NOT NULL,
    pnl REAL NOT NULL,
    yd_quantity INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (code, cond, direction)
);

CREATE TABLE IF NOT EXISTS position_details (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    code TEXT NOT NULL,
    buy_date TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    cost REAL NOT NULL,
    market_value REAL NOT NULL,
    pnl REAL NOT NULL,
    fee REAL NOT NULL,
    ex_dividends REAL NOT NULL,
    interest REAL NOT NULL,
    dseq TEXT NOT NULL,
    cond TEXT NOT NULL,
    direction TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_posd_code ON position_details(code);
CREATE INDEX IF NOT EXISTS idx_posd_buy_date ON position_details(buy_date);

CREATE TABLE IF NOT EXISTS settlements (
    t_day INTEGER PRIMARY KEY,
    date TEXT NOT NULL,
    amount REAL NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS account_snapshots (
    snapshot_date TEXT PRIMARY KEY,
    acc_balance REAL,
    total_cost REAL,
    total_market_value REAL,
    total_unrealized_pnl REAL,
    total_ex_dividends REAL,
    updated_at TEXT NOT NULL
);
"""

_EXTENDED_SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS contract_catalog (
    region TEXT NOT NULL,
    security_type TEXT NOT NULL,
    code TEXT NOT NULL,
    exchange TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    currency TEXT NOT NULL DEFAULT 'TWD',
    reference REAL,
    limit_up REAL,
    limit_down REAL,
    day_trade TEXT NOT NULL DEFAULT '',
    margin_loan_ratio REAL,
    short_margin_ratio REAL,
    margin_shortable INTEGER NOT NULL DEFAULT 0,
    sbl_shortable INTEGER NOT NULL DEFAULT 0,
    disposition_level INTEGER NOT NULL DEFAULT 0,
    attention_flag INTEGER NOT NULL DEFAULT 0,
    etf_constituent INTEGER NOT NULL DEFAULT 0,
    trading_suspended INTEGER NOT NULL DEFAULT 0,
    industry_l1 TEXT NOT NULL DEFAULT '',
    industry_l2 TEXT NOT NULL DEFAULT '',
    fund_category TEXT NOT NULL DEFAULT '',
    fund_sponsor TEXT NOT NULL DEFAULT '',
    expense_ratio REAL,
    dividend_frequency TEXT NOT NULL DEFAULT '',
    update_date TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (region, security_type, code)
);
CREATE INDEX IF NOT EXISTS idx_cc_code ON contract_catalog(code);

CREATE TABLE IF NOT EXISTS watchlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS watchlist_items (
    watchlist_id INTEGER NOT NULL REFERENCES watchlists(id) ON DELETE CASCADE,
    region TEXT NOT NULL DEFAULT 'TW',
    security_type TEXT NOT NULL DEFAULT 'STK',
    code TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0,
    added_at TEXT NOT NULL,
    PRIMARY KEY (watchlist_id, region, security_type, code)
);

CREATE TABLE IF NOT EXISTS trading_limits_snapshots (
    snapshot_date TEXT PRIMARY KEY,
    trading_limit INTEGER NOT NULL,
    trading_used INTEGER NOT NULL,
    trading_available INTEGER NOT NULL,
    margin_limit INTEGER NOT NULL,
    margin_used INTEGER NOT NULL,
    margin_available INTEGER NOT NULL,
    short_limit INTEGER NOT NULL,
    short_used INTEGER NOT NULL,
    short_available INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS profit_loss_summaries (
    begin_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    code TEXT NOT NULL,
    cond TEXT NOT NULL DEFAULT 'Cash',
    quantity INTEGER NOT NULL,
    entry_price REAL NOT NULL,
    cover_price REAL NOT NULL,
    entry_cost REAL NOT NULL,
    cover_cost REAL NOT NULL,
    buy_cost REAL NOT NULL,
    sell_cost REAL NOT NULL,
    pnl REAL NOT NULL,
    pnl_pct REAL NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (begin_date, end_date, code, cond)
);

CREATE TABLE IF NOT EXISTS market_snapshots (
    region TEXT NOT NULL,
    security_type TEXT NOT NULL,
    code TEXT NOT NULL,
    exchange TEXT NOT NULL,
    ts INTEGER NOT NULL,
    trade_date TEXT NOT NULL DEFAULT '',
    session TEXT NOT NULL DEFAULT '',
    open REAL,
    high REAL,
    low REAL,
    close REAL,
    reference REAL,
    change_price REAL,
    change_rate REAL,
    change_type TEXT NOT NULL DEFAULT '',
    average_price REAL,
    volume INTEGER,
    total_volume INTEGER,
    amount REAL,
    total_amount REAL,
    yesterday_volume REAL,
    volume_ratio REAL,
    buy_price REAL,
    buy_volume REAL,
    sell_price REAL,
    sell_volume REAL,
    ext_close REAL,
    ext_high REAL,
    ext_low REAL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (region, security_type, code)
);

CREATE TABLE IF NOT EXISTS daily_quotes (
    trade_date TEXT NOT NULL,
    code TEXT NOT NULL,
    open REAL NOT NULL,
    high REAL NOT NULL,
    low REAL NOT NULL,
    close REAL NOT NULL,
    volume INTEGER NOT NULL,
    transactions INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (trade_date, code)
);
CREATE INDEX IF NOT EXISTS idx_dq_code_date ON daily_quotes(code, trade_date);

CREATE TABLE IF NOT EXISTS kbars (
    region TEXT NOT NULL,
    code TEXT NOT NULL,
    ts INTEGER NOT NULL,
    open REAL NOT NULL,
    high REAL NOT NULL,
    low REAL NOT NULL,
    close REAL NOT NULL,
    volume INTEGER NOT NULL,
    amount REAL NOT NULL,
    session INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (region, code, ts)
);
CREATE INDEX IF NOT EXISTS idx_kbars_lookup ON kbars(region, code, ts);

CREATE TABLE IF NOT EXISTS regulatory_punish (
    code TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    announced_date TEXT NOT NULL DEFAULT '',
    interval TEXT NOT NULL DEFAULT '',
    unit_limit REAL,
    total_limit REAL,
    description TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (code, start_date, end_date)
);

CREATE TABLE IF NOT EXISTS regulatory_notice (
    code TEXT NOT NULL,
    announced_date TEXT NOT NULL,
    close REAL,
    reason TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (code, announced_date)
);

CREATE TABLE IF NOT EXISTS credit_enquires (
    code TEXT PRIMARY KEY,
    update_time TEXT NOT NULL,
    system TEXT NOT NULL DEFAULT '',
    margin_unit INTEGER NOT NULL,
    short_unit INTEGER NOT NULL,
    margin_loan_ratio INTEGER NOT NULL,
    short_margin_ratio INTEGER NOT NULL,
    synced_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS short_stock_sources (
    code TEXT PRIMARY KEY,
    short_stock_source INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    synced_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scanner_snapshots (
    scanner_type TEXT NOT NULL,
    trade_date TEXT NOT NULL,
    rank_pos INTEGER NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    ts INTEGER NOT NULL,
    open REAL,
    high REAL,
    low REAL,
    close REAL,
    price_range REAL,
    change_price REAL,
    average_price REAL,
    total_volume INTEGER,
    total_amount INTEGER,
    yesterday_volume INTEGER,
    volume_ratio REAL,
    bid_volumes INTEGER,
    ask_volumes INTEGER,
    rank_value REAL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (scanner_type, trade_date, rank_pos)
);

CREATE TABLE IF NOT EXISTS index_components_snapshot (
    index_code TEXT NOT NULL,
    code TEXT NOT NULL,
    category TEXT NOT NULL,
    price REAL,
    reference REAL,
    price_chg REAL,
    pct_chg REAL,
    points REAL,
    reference_weight_ppm INTEGER,
    total_amount INTEGER,
    amount_share_bps INTEGER,
    trading_status TEXT NOT NULL DEFAULT '',
    calculated_at TEXT NOT NULL,
    PRIMARY KEY (index_code, code)
);

CREATE TABLE IF NOT EXISTS index_industry_groups (
    index_code TEXT NOT NULL,
    category TEXT NOT NULL,
    name TEXT NOT NULL,
    item_count INTEGER NOT NULL,
    equal_weight_pct_chg REAL,
    weighted_pct_chg REAL,
    points REAL,
    reference_weight_ppm INTEGER,
    total_amount INTEGER,
    amount_share_bps INTEGER,
    advance_count INTEGER NOT NULL,
    decline_count INTEGER NOT NULL,
    unchanged_count INTEGER NOT NULL,
    breadth_bps INTEGER NOT NULL,
    calculated_at TEXT NOT NULL,
    PRIMARY KEY (index_code, category)
);

CREATE TABLE IF NOT EXISTS stream_signals_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    received_at TEXT NOT NULL,
    scanner_id TEXT NOT NULL,
    exchange TEXT NOT NULL,
    code TEXT NOT NULL,
    close REAL,
    pct_chg REAL,
    volume INTEGER,
    extra_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_signals_time ON stream_signals_log(received_at DESC);
"""

_DEFAULT_WATCHLIST_SEEDS: tuple[tuple[str, str, str, str], ...] = (
    ("TW", "IND", "IX0001", "加權指數"),
    ("TW", "IND", "IX0043", "櫃買指數"),
    ("TW", "STK", "2330", "台積電"),
    ("TW", "STK", "0050", "元大台灣50"),
    ("US", "IND", "NDX", "NASDAQ 100"),
    ("US", "STK", "AAPL", "Apple"),
)


class Storage:
    """SQLite WAL 本地交易紀錄與行情快取（單寫入鎖，供共用後端與 DuckDB 唯讀查詢共享）。"""

    def __init__(self, db_path: Path | str | None = None) -> None:
        """初始化 SQLite 資料庫路徑、啟用 WAL 並確保所有核心與擴充資料表存在。"""
        self.db_path = Path(db_path) if db_path is not None else resolve_default_db_path()
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._write_lock = threading.RLock()
        self.init_schema()

    def connect(self) -> sqlite3.Connection:
        """建立啟用 WAL、外鍵與 busy_timeout 的 SQLite 連線。"""
        con = sqlite3.connect(str(self.db_path), timeout=30.0)
        con.row_factory = sqlite3.Row
        con.execute("PRAGMA journal_mode = WAL")
        con.execute("PRAGMA synchronous = NORMAL")
        con.execute("PRAGMA busy_timeout = 30000")
        con.execute("PRAGMA foreign_keys = ON")
        return con

    def init_schema(self) -> None:
        """建立所有核心與擴充資料表及索引（完全向下相容既有 dahow.db）。"""
        with self._write_lock, self.connect() as con:
            con.executescript(_CORE_SCHEMA_SQL)
            con.executescript(_EXTENDED_SCHEMA_SQL)
            wl_cnt = int(con.execute("SELECT COUNT(*) FROM watchlists").fetchone()[0])
            if wl_cnt == 0:
                now = taipei_now().isoformat(timespec="seconds")
                cur = con.execute(
                    "INSERT INTO watchlists(name, sort_order, created_at, updated_at) VALUES (?, 0, ?, ?)",
                    ("核心觀察", now, now),
                )
                wl_id = cur.lastrowid
                if wl_id is not None:
                    con.executemany(
                        "INSERT OR IGNORE INTO watchlist_items"
                        "(watchlist_id, region, security_type, code, note, sort_order, added_at) "
                        "VALUES (?, ?, ?, ?, ?, ?, ?)",
                        [
                            (int(wl_id), region, sec_type, code, note, idx, now)
                            for idx, (region, sec_type, code, note) in enumerate(_DEFAULT_WATCHLIST_SEEDS)
                        ],
                    )

    # ---------------- Meta ----------------
    def set_meta(self, **kwargs: object) -> None:
        """寫入或更新 meta 鍵值對。"""
        with self._write_lock, self.connect() as con:
            con.executemany(
                "INSERT INTO meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [(k, "" if v is None else str(v)) for k, v in kwargs.items()],
            )

    def get_meta(self) -> dict[str, str]:
        """讀取所有 meta 鍵值對。"""
        with self.connect() as con:
            rows = con.execute("SELECT key, value FROM meta").fetchall()
            return {str(r["key"]): str(r["value"]) for r in rows}

    # ---------------- 快取區間計算 ----------------
    def missing_date_ranges(
        self,
        begin_date: str,
        end_date: str,
        *,
        require_details: bool = True,
        force: bool = False,
        recent_buffer_days: int = 3,
    ) -> list[tuple[str, str]]:
        """計算需要向 Shioaji 抓取的已實現日期缺口（每段 ≤ 360 天）。"""
        start = _parse_date(begin_date)
        end = _parse_date(end_date)
        if start > end:
            raise InvalidDateRangeError

        if force:
            return _split_chunk(start, end)

        safe_cutoff = taipei_today() - dt.timedelta(days=recent_buffer_days)

        with self.connect() as con:
            if require_details:
                rows = con.execute("SELECT begin_date, end_date FROM sync_ranges WHERE with_details = 1").fetchall()
            else:
                rows = con.execute("SELECT begin_date, end_date FROM sync_ranges").fetchall()

        covered: list[tuple[dt.date, dt.date]] = []
        for r in rows:
            cs = _parse_date(str(r["begin_date"]))
            ce = min(_parse_date(str(r["end_date"])), safe_cutoff)
            if cs <= ce:
                covered.append((cs, ce))

        gaps = _subtract_intervals((start, end), covered)
        out: list[tuple[str, str]] = []
        for gs, ge in gaps:
            out.extend(_split_chunk(gs, ge))
        return out

    def record_sync_range(
        self,
        begin_date: str,
        end_date: str,
        record_count: int,
        *,
        with_details: bool,
    ) -> None:
        """記錄已完成的同步日期區間。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute(
                "INSERT INTO sync_ranges(begin_date, end_date, record_count, with_details, synced_at) "
                "VALUES (?, ?, ?, ?, ?)",
                (begin_date, end_date, record_count, 1 if with_details else 0, now),
            )

    def get_cache_stats(self) -> CacheStats:
        """取得目前 SQLite 快取各資料表筆數與同步中繼資訊。"""
        with self.connect() as con:
            pl_row = con.execute(
                "SELECT COUNT(*) AS cnt, MIN(date) AS min_d, MAX(date) AS max_d, "
                "SUM(CASE WHEN details_fetched = 1 THEN 1 ELSE 0 END) AS detail_cnt "
                "FROM profit_loss"
            ).fetchone()
            pos_cnt = int(con.execute("SELECT COUNT(*) FROM positions").fetchone()[0])
            posd_cnt = int(con.execute("SELECT COUNT(*) FROM position_details").fetchone()[0])
            contract_cnt = int(con.execute("SELECT COUNT(*) FROM contracts").fetchone()[0])
            catalog_cnt = int(con.execute("SELECT COUNT(*) FROM contract_catalog").fetchone()[0])
            snap_cnt = int(con.execute("SELECT COUNT(*) FROM market_snapshots").fetchone()[0])
            dq_cnt = int(con.execute("SELECT COUNT(*) FROM daily_quotes").fetchone()[0])
            kbars_cnt = int(con.execute("SELECT COUNT(*) FROM kbars").fetchone()[0])
            punish_cnt = int(con.execute("SELECT COUNT(*) FROM regulatory_punish").fetchone()[0])
            notice_cnt = int(con.execute("SELECT COUNT(*) FROM regulatory_notice").fetchone()[0])
            idx_cnt = int(con.execute("SELECT COUNT(*) FROM index_components_snapshot").fetchone()[0])
            wl_cnt = int(con.execute("SELECT COUNT(*) FROM watchlists").fetchone()[0])
        meta = self.get_meta()
        return {
            "profit_loss_count": int(pl_row["cnt"] or 0),
            "profit_loss_detail_count": int(pl_row["detail_cnt"] or 0),
            "min_date": str(pl_row["min_d"] or ""),
            "max_date": str(pl_row["max_d"] or ""),
            "positions_count": pos_cnt,
            "position_details_count": posd_cnt,
            "contracts_count": contract_cnt,
            "catalog_count": catalog_cnt,
            "snapshots_count": snap_cnt,
            "daily_quotes_count": dq_cnt,
            "kbars_count": kbars_cnt,
            "punish_count": punish_cnt,
            "notice_count": notice_cnt,
            "index_components_count": idx_cnt,
            "watchlists_count": wl_cnt,
            "last_sync_at": meta.get("last_sync_at", ""),
            "last_balance": meta.get("last_balance", ""),
            "last_balance_date": meta.get("last_balance_date", ""),
            "last_usage_mb": meta.get("last_usage_mb", ""),
            "last_usage_limit_mb": meta.get("last_usage_limit_mb", ""),
            "last_usage_connections": meta.get("last_usage_connections", ""),
            "signed": meta.get("signed", ""),
            "db_path": str(self.db_path),
        }

    # ---------------- 標的名稱與跨市場主檔快取 ----------------
    def get_missing_contract_codes(self, codes: Iterable[str]) -> list[str]:
        """找出尚未快取於 contracts 資料表的台股標的代碼。"""
        unique = sorted({c for c in codes if c})
        if not unique:
            return []
        with self.connect() as con:
            placeholders = ",".join("?" for _ in unique)
            query = f"SELECT code FROM contracts WHERE code IN ({placeholders})"  # noqa: S608
            existing = {str(r[0]) for r in con.execute(query, unique).fetchall()}
        return [c for c in unique if c not in existing]

    def get_tracked_tw_stock_codes(self) -> list[str]:
        """取得目前持股與台股自選股之所有不重複代碼。"""
        with self.connect() as con:
            rows = con.execute(
                """
                SELECT code FROM positions
                UNION
                SELECT code FROM watchlist_items WHERE region = 'TW' AND security_type = 'STK'
                ORDER BY code
                """
            ).fetchall()
            return [str(r["code"]) for r in rows]

    def upsert_contracts(self, rows: Sequence[ContractRow]) -> None:
        """批次寫入或更新台股標的名稱快取。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                "INSERT INTO contracts(code, name, exchange, category, reference, updated_at) "
                "VALUES (?, ?, ?, ?, ?, ?) "
                "ON CONFLICT(code) DO UPDATE SET "
                "name = excluded.name, exchange = excluded.exchange, "
                "category = excluded.category, reference = excluded.reference, "
                "updated_at = excluded.updated_at",
                [(r["code"], r["name"], r["exchange"], r["category"], r["reference"], now) for r in rows],
            )

    def upsert_contract_catalog(self, rows: Sequence[ContractCatalogRow]) -> None:
        """批次寫入或更新跨市場商品主檔（同時同步 TW 標的至 contracts 表維持相容）。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO contract_catalog(
                    region, security_type, code, exchange, name, category, currency,
                    reference, limit_up, limit_down, day_trade, margin_loan_ratio,
                    short_margin_ratio, margin_shortable, sbl_shortable,
                    disposition_level, attention_flag, etf_constituent, trading_suspended,
                    industry_l1, industry_l2, fund_category, fund_sponsor,
                    expense_ratio, dividend_frequency, update_date, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(region, security_type, code) DO UPDATE SET
                    exchange = excluded.exchange,
                    name = excluded.name,
                    category = excluded.category,
                    currency = excluded.currency,
                    reference = excluded.reference,
                    limit_up = excluded.limit_up,
                    limit_down = excluded.limit_down,
                    day_trade = excluded.day_trade,
                    margin_loan_ratio = excluded.margin_loan_ratio,
                    short_margin_ratio = excluded.short_margin_ratio,
                    margin_shortable = excluded.margin_shortable,
                    sbl_shortable = excluded.sbl_shortable,
                    disposition_level = excluded.disposition_level,
                    attention_flag = excluded.attention_flag,
                    etf_constituent = excluded.etf_constituent,
                    trading_suspended = excluded.trading_suspended,
                    industry_l1 = excluded.industry_l1,
                    industry_l2 = excluded.industry_l2,
                    fund_category = excluded.fund_category,
                    fund_sponsor = excluded.fund_sponsor,
                    expense_ratio = excluded.expense_ratio,
                    dividend_frequency = excluded.dividend_frequency,
                    update_date = excluded.update_date,
                    updated_at = excluded.updated_at
                """,
                [
                    (
                        r["region"],
                        r["security_type"],
                        r["code"],
                        r["exchange"],
                        r["name"],
                        r["category"],
                        r["currency"],
                        r["reference"],
                        r["limit_up"],
                        r["limit_down"],
                        r["day_trade"],
                        r["margin_loan_ratio"],
                        r["short_margin_ratio"],
                        r["margin_shortable"],
                        r["sbl_shortable"],
                        r["disposition_level"],
                        r["attention_flag"],
                        r["etf_constituent"],
                        r["trading_suspended"],
                        r["industry_l1"],
                        r["industry_l2"],
                        r["fund_category"],
                        r["fund_sponsor"],
                        r["expense_ratio"],
                        r["dividend_frequency"],
                        r["update_date"],
                        now,
                    )
                    for r in rows
                ],
            )
            tw_rows = [
                (r["code"], r["name"] or r["code"], r["exchange"], r["category"], r["reference"], now)
                for r in rows
                if r["region"] == "TW" and r["security_type"] == "STK"
            ]
            if tw_rows:
                con.executemany(
                    "INSERT INTO contracts(code, name, exchange, category, reference, updated_at) "
                    "VALUES (?, ?, ?, ?, ?, ?) "
                    "ON CONFLICT(code) DO UPDATE SET "
                    "name = excluded.name, exchange = excluded.exchange, "
                    "category = excluded.category, reference = excluded.reference, "
                    "updated_at = excluded.updated_at",
                    tw_rows,
                )

    # ---------------- 已實現損益與官方彙總 ----------------
    def upsert_profit_loss_batch(self, items: Sequence[ProfitLossRow]) -> list[tuple[int, bool]]:
        """寫入或更新一批已實現損益紀錄，回傳每筆對應的 (db_row_id, already_has_details)。"""
        now = taipei_now().isoformat(timespec="seconds")
        results: list[tuple[int, bool]] = []
        with self._write_lock, self.connect() as con:
            for item in items:
                con.execute(
                    """
                    INSERT INTO profit_loss(
                        dedup_key, date, code, quantity, price, pnl, pr_ratio,
                        cond, dseq, seqno, details_fetched, synced_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)
                    ON CONFLICT(dedup_key) DO UPDATE SET
                        quantity = excluded.quantity,
                        price = excluded.price,
                        pnl = excluded.pnl,
                        pr_ratio = excluded.pr_ratio,
                        synced_at = excluded.synced_at
                    """,
                    (
                        item["dedup_key"],
                        item["date"],
                        item["code"],
                        item["quantity"],
                        item["price"],
                        item["pnl"],
                        item["pr_ratio"],
                        item["cond"],
                        item["dseq"],
                        item["seqno"],
                        now,
                    ),
                )
                row = con.execute(
                    "SELECT id, details_fetched FROM profit_loss WHERE dedup_key = ?",
                    (item["dedup_key"],),
                ).fetchone()
                results.append((int(row["id"]), bool(row["details_fetched"])))
        return results

    def replace_profit_loss_details(self, pl_id: int, details: Sequence[ProfitLossDetailRow]) -> None:
        """取代指定已實現損益紀錄的逐筆買入明細並標記為已抓取。"""
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM profit_loss_details WHERE pl_id = ?", (pl_id,))
            if details:
                con.executemany(
                    """
                    INSERT INTO profit_loss_details(
                        pl_id, buy_date, code, quantity, buy_price, cost, fee, tax,
                        ex_dividend_amt, interest, dseq, trade_type, cond
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            pl_id,
                            d["buy_date"],
                            d["code"],
                            d["quantity"],
                            d["buy_price"],
                            d["cost"],
                            d["fee"],
                            d["tax"],
                            d["ex_dividend_amt"],
                            d["interest"],
                            d["dseq"],
                            d["trade_type"],
                            d["cond"],
                        )
                        for d in details
                    ],
                )
            con.execute("UPDATE profit_loss SET details_fetched = 1 WHERE id = ?", (pl_id,))

    def replace_profit_loss_summaries(
        self,
        begin_date: str,
        end_date: str,
        rows: Sequence[ProfitLossSummaryRow],
    ) -> None:
        """取代指定日期區間的官方已實現損益彙總紀錄。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute(
                "DELETE FROM profit_loss_summaries WHERE begin_date = ? AND end_date = ?",
                (begin_date, end_date),
            )
            if rows:
                con.executemany(
                    """
                    INSERT INTO profit_loss_summaries(
                        begin_date, end_date, code, cond, quantity, entry_price, cover_price,
                        entry_cost, cover_cost, buy_cost, sell_cost, pnl, pnl_pct, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(begin_date, end_date, code, cond) DO UPDATE SET
                        quantity = excluded.quantity,
                        entry_price = excluded.entry_price,
                        cover_price = excluded.cover_price,
                        entry_cost = excluded.entry_cost,
                        cover_cost = excluded.cover_cost,
                        buy_cost = excluded.buy_cost,
                        sell_cost = excluded.sell_cost,
                        pnl = excluded.pnl,
                        pnl_pct = excluded.pnl_pct,
                        updated_at = excluded.updated_at
                    """,
                    [
                        (
                            r["begin_date"],
                            r["end_date"],
                            r["code"],
                            r["cond"],
                            r["quantity"],
                            r["entry_price"],
                            r["cover_price"],
                            r["entry_cost"],
                            r["cover_cost"],
                            r["buy_cost"],
                            r["sell_cost"],
                            r["pnl"],
                            r["pnl_pct"],
                            now,
                        )
                        for r in rows
                    ],
                )

    # ---------------- 持倉 / 交割 / 額度 / 帳戶快照 ----------------
    def replace_positions(
        self,
        positions: Sequence[PositionRow],
        details: Sequence[PositionDetailRow],
    ) -> None:
        """取代目前持股與逐筆買入明細快取。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM positions")
            con.execute("DELETE FROM position_details")
            if positions:
                con.executemany(
                    """
                    INSERT INTO positions(
                        code, cond, direction, quantity, avg_price, last_price,
                        pnl, yd_quantity, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            p["code"],
                            p["cond"],
                            p["direction"],
                            p["quantity"],
                            p["avg_price"],
                            p["last_price"],
                            p["pnl"],
                            p["yd_quantity"],
                            now,
                        )
                        for p in positions
                    ],
                )
            if details:
                con.executemany(
                    """
                    INSERT INTO position_details(
                        code, buy_date, quantity, cost, market_value, pnl,
                        fee, ex_dividends, interest, dseq, cond, direction, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            d["code"],
                            d["buy_date"],
                            d["quantity"],
                            d["cost"],
                            d["market_value"],
                            d["pnl"],
                            d["fee"],
                            d["ex_dividends"],
                            d["interest"],
                            d["dseq"],
                            d["cond"],
                            d["direction"],
                            now,
                        )
                        for d in details
                    ],
                )

    def replace_settlements(self, settlements: Sequence[SettlementRow]) -> None:
        """取代近期交割款快取。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM settlements")
            if settlements:
                con.executemany(
                    "INSERT INTO settlements(t_day, date, amount, updated_at) VALUES (?, ?, ?, ?)",
                    [(s["t_day"], s["date"], s["amount"], now) for s in settlements],
                )

    def upsert_trading_limits(self, row: TradingLimitsRow) -> None:
        """寫入或更新當日電子與資券交易額度快照。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute(
                """
                INSERT INTO trading_limits_snapshots(
                    snapshot_date, trading_limit, trading_used, trading_available,
                    margin_limit, margin_used, margin_available,
                    short_limit, short_used, short_available, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(snapshot_date) DO UPDATE SET
                    trading_limit = excluded.trading_limit,
                    trading_used = excluded.trading_used,
                    trading_available = excluded.trading_available,
                    margin_limit = excluded.margin_limit,
                    margin_used = excluded.margin_used,
                    margin_available = excluded.margin_available,
                    short_limit = excluded.short_limit,
                    short_used = excluded.short_used,
                    short_available = excluded.short_available,
                    updated_at = excluded.updated_at
                """,
                (
                    row["snapshot_date"],
                    row["trading_limit"],
                    row["trading_used"],
                    row["trading_available"],
                    row["margin_limit"],
                    row["margin_used"],
                    row["margin_available"],
                    row["short_limit"],
                    row["short_used"],
                    row["short_available"],
                    now,
                ),
            )

    def get_latest_trading_limits(self) -> dict[str, object] | None:
        """讀取最新一筆交易額度快照（供盤後優雅降級顯示）。"""
        with self.connect() as con:
            row = con.execute(
                """
                SELECT snapshot_date, trading_limit, trading_used, trading_available,
                       margin_limit, margin_used, margin_available,
                       short_limit, short_used, short_available, updated_at
                FROM trading_limits_snapshots
                ORDER BY snapshot_date DESC
                LIMIT 1
                """
            ).fetchone()
            if row is None:
                return None
            return {
                "snapshot_date": str(row["snapshot_date"]),
                "trading_limit": int(row["trading_limit"]),
                "trading_used": int(row["trading_used"]),
                "trading_available": int(row["trading_available"]),
                "margin_limit": int(row["margin_limit"]),
                "margin_used": int(row["margin_used"]),
                "margin_available": int(row["margin_available"]),
                "short_limit": int(row["short_limit"]),
                "short_used": int(row["short_used"]),
                "short_available": int(row["short_available"]),
                "updated_at": str(row["updated_at"]),
            }

    def upsert_account_snapshot(
        self,
        *,
        acc_balance: float | None,
        total_cost: float,
        total_market_value: float,
        total_unrealized_pnl: float,
        total_ex_dividends: float,
    ) -> None:
        """寫入或更新今日帳戶資產快照。"""
        today = taipei_today().isoformat()
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute(
                """
                INSERT INTO account_snapshots(
                    snapshot_date, acc_balance, total_cost, total_market_value,
                    total_unrealized_pnl, total_ex_dividends, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(snapshot_date) DO UPDATE SET
                    acc_balance = excluded.acc_balance,
                    total_cost = excluded.total_cost,
                    total_market_value = excluded.total_market_value,
                    total_unrealized_pnl = excluded.total_unrealized_pnl,
                    total_ex_dividends = excluded.total_ex_dividends,
                    updated_at = excluded.updated_at
                """,
                (today, acc_balance, total_cost, total_market_value, total_unrealized_pnl, total_ex_dividends, now),
            )

    # ---------------- 本地自選股 CRUD ----------------
    def list_watchlists(self) -> list[WatchlistRow]:
        """列出所有本地自選股群組與項目數。"""
        with self.connect() as con:
            rows = con.execute(
                """
                SELECT w.id, w.name, w.sort_order, COUNT(i.code) AS item_count
                FROM watchlists w
                LEFT JOIN watchlist_items i ON i.watchlist_id = w.id
                GROUP BY w.id, w.name, w.sort_order
                ORDER BY w.sort_order ASC, w.id ASC
                """
            ).fetchall()
            return [
                {
                    "id": int(r["id"]),
                    "name": str(r["name"]),
                    "sort_order": int(r["sort_order"]),
                    "item_count": int(r["item_count"]),
                }
                for r in rows
            ]

    def create_watchlist(self, name: str) -> WatchlistRow:
        """建立新的本地自選股群組並回傳群組資料。"""
        cleaned = name.strip()
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            max_order = int(con.execute("SELECT COALESCE(MAX(sort_order), -1) FROM watchlists").fetchone()[0])
            try:
                cur = con.execute(
                    "INSERT INTO watchlists(name, sort_order, created_at, updated_at) VALUES (?, ?, ?, ?)",
                    (cleaned, max_order + 1, now, now),
                )
            except sqlite3.IntegrityError as exc:
                raise DuplicateWatchlistNameError(cleaned) from exc
            return {
                "id": int(cur.lastrowid or 0),
                "name": cleaned,
                "sort_order": max_order + 1,
                "item_count": 0,
            }

    def rename_watchlist(self, watchlist_id: int, name: str) -> WatchlistRow:
        """重新命名既有本地自選股群組。"""
        cleaned = name.strip()
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            existing = con.execute("SELECT sort_order FROM watchlists WHERE id = ?", (watchlist_id,)).fetchone()
            if existing is None:
                raise WatchlistNotFoundError(watchlist_id)
            try:
                con.execute(
                    "UPDATE watchlists SET name = ?, updated_at = ? WHERE id = ?",
                    (cleaned, now, watchlist_id),
                )
            except sqlite3.IntegrityError as exc:
                raise DuplicateWatchlistNameError(cleaned) from exc
            item_cnt = int(
                con.execute(
                    "SELECT COUNT(*) FROM watchlist_items WHERE watchlist_id = ?",
                    (watchlist_id,),
                ).fetchone()[0]
            )
            return {
                "id": watchlist_id,
                "name": cleaned,
                "sort_order": int(existing["sort_order"]),
                "item_count": item_cnt,
            }

    def delete_watchlist(self, watchlist_id: int) -> bool:
        """刪除指定本地自選股群組（連同其項目）。"""
        with self._write_lock, self.connect() as con:
            cur = con.execute("DELETE FROM watchlists WHERE id = ?", (watchlist_id,))
            return cur.rowcount > 0

    def list_watchlist_items(self, watchlist_id: int) -> list[WatchlistItemRow]:
        """列出指定自選股群組的所有標的項目。"""
        with self.connect() as con:
            rows = con.execute(
                """
                SELECT watchlist_id, region, security_type, code, note, sort_order, added_at
                FROM watchlist_items
                WHERE watchlist_id = ?
                ORDER BY sort_order ASC, added_at ASC
                """,
                (watchlist_id,),
            ).fetchall()
            return [
                {
                    "watchlist_id": int(r["watchlist_id"]),
                    "region": str(r["region"]),
                    "security_type": str(r["security_type"]),
                    "code": str(r["code"]),
                    "note": str(r["note"]),
                    "sort_order": int(r["sort_order"]),
                    "added_at": str(r["added_at"]),
                }
                for r in rows
            ]

    def add_watchlist_item(
        self,
        watchlist_id: int,
        code: str,
        *,
        region: str = "TW",
        security_type: str = "STK",
        note: str = "",
    ) -> WatchlistItemRow:
        """新增或更新自選股項目（支援 TW/US 股票與指數）。"""
        now = taipei_now().isoformat(timespec="seconds")
        norm_code = code.strip().upper()
        norm_region = region.strip().upper()
        norm_sec = security_type.strip().upper()
        norm_note = note.strip()
        with self._write_lock, self.connect() as con:
            exists = con.execute("SELECT 1 FROM watchlists WHERE id = ?", (watchlist_id,)).fetchone()
            if exists is None:
                raise WatchlistNotFoundError(watchlist_id)
            max_order = int(
                con.execute(
                    "SELECT COALESCE(MAX(sort_order), -1) FROM watchlist_items WHERE watchlist_id = ?",
                    (watchlist_id,),
                ).fetchone()[0]
            )
            con.execute(
                """
                INSERT INTO watchlist_items(watchlist_id, region, security_type, code, note, sort_order, added_at)
                VALUES (?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(watchlist_id, region, security_type, code) DO UPDATE SET note = excluded.note
                """,
                (watchlist_id, norm_region, norm_sec, norm_code, norm_note, max_order + 1, now),
            )
            con.execute("UPDATE watchlists SET updated_at = ? WHERE id = ?", (now, watchlist_id))
            return {
                "watchlist_id": watchlist_id,
                "region": norm_region,
                "security_type": norm_sec,
                "code": norm_code,
                "note": norm_note,
                "sort_order": max_order + 1,
                "added_at": now,
            }

    def remove_watchlist_item(
        self,
        watchlist_id: int,
        code: str,
        *,
        region: str | None = None,
        security_type: str | None = None,
    ) -> int:
        """自指定自選股群組移除標的（未指定 region/security_type 時依 code 移除）。"""
        now = taipei_now().isoformat(timespec="seconds")
        norm_code = code.strip().upper()
        with self._write_lock, self.connect() as con:
            if region is not None and region != "" and security_type is not None and security_type != "":
                cur = con.execute(
                    "DELETE FROM watchlist_items "
                    "WHERE watchlist_id = ? AND region = ? AND security_type = ? AND code = ?",
                    (watchlist_id, region.strip().upper(), security_type.strip().upper(), norm_code),
                )
            elif region is not None and region != "":
                cur = con.execute(
                    "DELETE FROM watchlist_items WHERE watchlist_id = ? AND region = ? AND code = ?",
                    (watchlist_id, region.strip().upper(), norm_code),
                )
            else:
                cur = con.execute(
                    "DELETE FROM watchlist_items WHERE watchlist_id = ? AND code = ?",
                    (watchlist_id, norm_code),
                )
            con.execute("UPDATE watchlists SET updated_at = ? WHERE id = ?", (now, watchlist_id))
            return cur.rowcount

    # ---------------- 市場行情 / K棒 / 監理 / 籌碼 / 排行 / 大盤結構 ----------------
    def upsert_market_snapshots(self, rows: Sequence[MarketSnapshotRow]) -> None:
        """批次寫入或更新市場快照（TW + US）。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO market_snapshots(
                    region, security_type, code, exchange, ts, trade_date, session,
                    open, high, low, close, reference, change_price, change_rate,
                    change_type, average_price, volume, total_volume, amount, total_amount,
                    yesterday_volume, volume_ratio, buy_price, buy_volume, sell_price,
                    sell_volume, ext_close, ext_high, ext_low, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(region, security_type, code) DO UPDATE SET
                    exchange = excluded.exchange,
                    ts = excluded.ts,
                    trade_date = excluded.trade_date,
                    session = excluded.session,
                    open = excluded.open,
                    high = excluded.high,
                    low = excluded.low,
                    close = excluded.close,
                    reference = excluded.reference,
                    change_price = excluded.change_price,
                    change_rate = excluded.change_rate,
                    change_type = excluded.change_type,
                    average_price = excluded.average_price,
                    volume = excluded.volume,
                    total_volume = excluded.total_volume,
                    amount = excluded.amount,
                    total_amount = excluded.total_amount,
                    yesterday_volume = excluded.yesterday_volume,
                    volume_ratio = excluded.volume_ratio,
                    buy_price = excluded.buy_price,
                    buy_volume = excluded.buy_volume,
                    sell_price = excluded.sell_price,
                    sell_volume = excluded.sell_volume,
                    ext_close = excluded.ext_close,
                    ext_high = excluded.ext_high,
                    ext_low = excluded.ext_low,
                    updated_at = excluded.updated_at
                """,
                [
                    (
                        r["region"],
                        r["security_type"],
                        r["code"],
                        r["exchange"],
                        r["ts"],
                        r["trade_date"],
                        r["session"],
                        r["open"],
                        r["high"],
                        r["low"],
                        r["close"],
                        r["reference"],
                        r["change_price"],
                        r["change_rate"],
                        r["change_type"],
                        r["average_price"],
                        r["volume"],
                        r["total_volume"],
                        r["amount"],
                        r["total_amount"],
                        r["yesterday_volume"],
                        r["volume_ratio"],
                        r["buy_price"],
                        r["buy_volume"],
                        r["sell_price"],
                        r["sell_volume"],
                        r["ext_close"],
                        r["ext_high"],
                        r["ext_low"],
                        now,
                    )
                    for r in rows
                ],
            )

    def upsert_daily_quotes(self, rows: Sequence[DailyQuoteRow]) -> None:
        """批次寫入或更新全市場每日行情。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO daily_quotes(
                    trade_date, code, open, high, low, close, volume, transactions, amount, synced_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(trade_date, code) DO UPDATE SET
                    open = excluded.open,
                    high = excluded.high,
                    low = excluded.low,
                    close = excluded.close,
                    volume = excluded.volume,
                    transactions = excluded.transactions,
                    amount = excluded.amount,
                    synced_at = excluded.synced_at
                """,
                [
                    (
                        r["trade_date"],
                        r["code"],
                        r["open"],
                        r["high"],
                        r["low"],
                        r["close"],
                        r["volume"],
                        r["transactions"],
                        r["amount"],
                        now,
                    )
                    for r in rows
                ],
            )

    def upsert_kbars(self, rows: Sequence[KBarRow]) -> None:
        """批次寫入或更新歷史 1 分 K 棒資料。"""
        if not rows:
            return
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO kbars(region, code, ts, open, high, low, close, volume, amount, session)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(region, code, ts) DO UPDATE SET
                    open = excluded.open,
                    high = excluded.high,
                    low = excluded.low,
                    close = excluded.close,
                    volume = excluded.volume,
                    amount = excluded.amount,
                    session = excluded.session
                """,
                [
                    (
                        r["region"],
                        r["code"],
                        r["ts"],
                        r["open"],
                        r["high"],
                        r["low"],
                        r["close"],
                        r["volume"],
                        r["amount"],
                        r["session"],
                    )
                    for r in rows
                ],
            )

    def replace_regulatory_punish(self, rows: Sequence[PunishRow]) -> None:
        """取代目前處置股快取。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM regulatory_punish")
            if rows:
                con.executemany(
                    """
                    INSERT OR REPLACE INTO regulatory_punish(
                        code, start_date, end_date, announced_date, interval,
                        unit_limit, total_limit, description, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            r["code"],
                            r["start_date"],
                            r["end_date"],
                            r["announced_date"],
                            r["interval"],
                            r["unit_limit"],
                            r["total_limit"],
                            r["description"],
                            now,
                        )
                        for r in rows
                    ],
                )

    def replace_regulatory_notice(self, rows: Sequence[NoticeRow]) -> None:
        """取代目前注意股快取。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM regulatory_notice")
            if rows:
                con.executemany(
                    """
                    INSERT OR REPLACE INTO regulatory_notice(
                        code, announced_date, close, reason, updated_at
                    ) VALUES (?, ?, ?, ?, ?)
                    """,
                    [(r["code"], r["announced_date"], r["close"], r["reason"], now) for r in rows],
                )

    def upsert_credit_enquires(self, rows: Sequence[CreditEnquireRow]) -> None:
        """批次寫入或更新資券餘額快取。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO credit_enquires(
                    code, update_time, system, margin_unit, short_unit,
                    margin_loan_ratio, short_margin_ratio, synced_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(code) DO UPDATE SET
                    update_time = excluded.update_time,
                    system = excluded.system,
                    margin_unit = excluded.margin_unit,
                    short_unit = excluded.short_unit,
                    margin_loan_ratio = excluded.margin_loan_ratio,
                    short_margin_ratio = excluded.short_margin_ratio,
                    synced_at = excluded.synced_at
                """,
                [
                    (
                        r["code"],
                        r["update_time"],
                        r["system"],
                        r["margin_unit"],
                        r["short_unit"],
                        r["margin_loan_ratio"],
                        r["short_margin_ratio"],
                        now,
                    )
                    for r in rows
                ],
            )

    def upsert_short_stock_sources(self, rows: Sequence[ShortStockSourceRow]) -> None:
        """批次寫入或更新或有券源快取。"""
        if not rows:
            return
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.executemany(
                """
                INSERT INTO short_stock_sources(code, short_stock_source, ts, synced_at)
                VALUES (?, ?, ?, ?)
                ON CONFLICT(code) DO UPDATE SET
                    short_stock_source = excluded.short_stock_source,
                    ts = excluded.ts,
                    synced_at = excluded.synced_at
                """,
                [(r["code"], r["short_stock_source"], r["ts"], now) for r in rows],
            )

    def replace_scanner_snapshot(
        self,
        scanner_type: str,
        trade_date: str,
        rows: Sequence[ScannerSnapshotRow],
    ) -> None:
        """取代指定排行榜類型的當日排行快照。"""
        now = taipei_now().isoformat(timespec="seconds")
        with self._write_lock, self.connect() as con:
            con.execute(
                "DELETE FROM scanner_snapshots WHERE scanner_type = ? AND trade_date = ?",
                (scanner_type, trade_date),
            )
            if rows:
                con.executemany(
                    """
                    INSERT INTO scanner_snapshots(
                        scanner_type, trade_date, rank_pos, code, name, ts,
                        open, high, low, close, price_range, change_price, average_price,
                        total_volume, total_amount, yesterday_volume, volume_ratio,
                        bid_volumes, ask_volumes, rank_value, synced_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            r["scanner_type"],
                            r["trade_date"],
                            r["rank_pos"],
                            r["code"],
                            r["name"],
                            r["ts"],
                            r["open"],
                            r["high"],
                            r["low"],
                            r["close"],
                            r["price_range"],
                            r["change_price"],
                            r["average_price"],
                            r["total_volume"],
                            r["total_amount"],
                            r["yesterday_volume"],
                            r["volume_ratio"],
                            r["bid_volumes"],
                            r["ask_volumes"],
                            r["rank_value"],
                            now,
                        )
                        for r in rows
                    ],
                )

    def replace_index_components(
        self,
        index_code: str,
        entries: Sequence[IndexComponentRow],
        groups: Sequence[IndexIndustryGroupRow],
    ) -> None:
        """取代指定大盤指數（IX0001 / IX0043）成分股與產業類股結構快照。"""
        with self._write_lock, self.connect() as con:
            con.execute("DELETE FROM index_components_snapshot WHERE index_code = ?", (index_code,))
            con.execute("DELETE FROM index_industry_groups WHERE index_code = ?", (index_code,))
            if entries:
                con.executemany(
                    """
                    INSERT INTO index_components_snapshot(
                        index_code, code, category, price, reference, price_chg, pct_chg,
                        points, reference_weight_ppm, total_amount, amount_share_bps,
                        trading_status, calculated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            r["index_code"],
                            r["code"],
                            r["category"],
                            r["price"],
                            r["reference"],
                            r["price_chg"],
                            r["pct_chg"],
                            r["points"],
                            r["reference_weight_ppm"],
                            r["total_amount"],
                            r["amount_share_bps"],
                            r["trading_status"],
                            r["calculated_at"],
                        )
                        for r in entries
                    ],
                )
            if groups:
                con.executemany(
                    """
                    INSERT INTO index_industry_groups(
                        index_code, category, name, item_count, equal_weight_pct_chg,
                        weighted_pct_chg, points, reference_weight_ppm, total_amount,
                        amount_share_bps, advance_count, decline_count, unchanged_count,
                        breadth_bps, calculated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            g["index_code"],
                            g["category"],
                            g["name"],
                            g["item_count"],
                            g["equal_weight_pct_chg"],
                            g["weighted_pct_chg"],
                            g["points"],
                            g["reference_weight_ppm"],
                            g["total_amount"],
                            g["amount_share_bps"],
                            g["advance_count"],
                            g["decline_count"],
                            g["unchanged_count"],
                            g["breadth_bps"],
                            g["calculated_at"],
                        )
                        for g in groups
                    ],
                )

    def append_stream_signal(self, row: StreamSignalRow, *, max_rows: int = 1000) -> None:
        """寫入即時異動訊號並自動修剪過舊紀錄。"""
        with self._write_lock, self.connect() as con:
            con.execute(
                """
                INSERT INTO stream_signals_log(
                    received_at, scanner_id, exchange, code, close, pct_chg, volume, extra_json
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    row["received_at"],
                    row["scanner_id"],
                    row["exchange"],
                    row["code"],
                    row["close"],
                    row["pct_chg"],
                    row["volume"],
                    row["extra_json"],
                ),
            )
            con.execute(
                "DELETE FROM stream_signals_log WHERE id NOT IN "
                "(SELECT id FROM stream_signals_log ORDER BY id DESC LIMIT ?)",
                (max_rows,),
            )

    def clear_all_cache(self) -> None:
        """清除所有同步快取資料（保留資料表結構與使用者本地自選股）。"""
        with self._write_lock, self.connect() as con:
            con.executescript(
                """
                DELETE FROM profit_loss_details;
                DELETE FROM profit_loss;
                DELETE FROM profit_loss_summaries;
                DELETE FROM sync_ranges;
                DELETE FROM positions;
                DELETE FROM position_details;
                DELETE FROM settlements;
                DELETE FROM trading_limits_snapshots;
                DELETE FROM account_snapshots;
                DELETE FROM market_snapshots;
                DELETE FROM daily_quotes;
                DELETE FROM kbars;
                DELETE FROM regulatory_punish;
                DELETE FROM regulatory_notice;
                DELETE FROM credit_enquires;
                DELETE FROM short_stock_sources;
                DELETE FROM scanner_snapshots;
                DELETE FROM index_components_snapshot;
                DELETE FROM index_industry_groups;
                DELETE FROM stream_signals_log;
                DELETE FROM meta;
                """
            )
