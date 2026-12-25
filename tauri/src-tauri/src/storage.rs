//! SQLite WAL local cache storage layer (25 tables + indexes + default watchlist seeds).
//!
//! Independent local storage for the Tauri desktop app (default: `tauri/data/dahow.db`).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{Duration, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::config::{taipei_now_iso, taipei_today};

/// Conservative chunk limit (`<= 360` days) for Shioaji profit/loss date-range queries.
pub const MAX_CHUNK_DAYS: i64 = 360;

/// Splits an inclusive `YYYY-MM-DD` range into API-safe chunks of at most [`MAX_CHUNK_DAYS`].
pub fn chunk_date_range(
    begin_date: &str,
    end_date: &str,
) -> Result<Vec<(String, String)>, StorageError> {
    let start = NaiveDate::parse_from_str(begin_date, "%Y-%m-%d")
        .map_err(|_| StorageError::InvalidDateRange)?;
    let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
        .map_err(|_| StorageError::InvalidDateRange)?;
    if start > end {
        return Err(StorageError::InvalidDateRange);
    }
    Ok(split_chunk(start, end, MAX_CHUNK_DAYS))
}

#[derive(Debug)]
pub enum StorageError {
    InvalidDateRange,
    WatchlistNotFound(i64),
    DuplicateWatchlist(String),
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDateRange => write!(f, "起始日期不可晚於結束日期"),
            Self::WatchlistNotFound(id) => write!(f, "找不到自選股群組：{id}"),
            Self::DuplicateWatchlist(name) => write!(f, "自選股群組名稱已存在：{name}"),
            Self::Sqlite(err) => write!(f, "SQLite 錯誤：{err}"),
            Self::Io(err) => write!(f, "檔案系統錯誤：{err}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

impl From<std::io::Error> for StorageError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub profit_loss_count: i64,
    pub profit_loss_detail_count: i64,
    pub min_date: String,
    pub max_date: String,
    pub positions_count: i64,
    pub position_details_count: i64,
    pub contracts_count: i64,
    pub catalog_count: i64,
    pub snapshots_count: i64,
    pub daily_quotes_count: i64,
    pub kbars_count: i64,
    pub punish_count: i64,
    pub notice_count: i64,
    pub index_components_count: i64,
    pub watchlists_count: i64,
    pub last_sync_at: String,
    pub last_balance: String,
    pub last_balance_date: String,
    pub last_usage_mb: String,
    pub last_usage_limit_mb: String,
    pub last_usage_connections: String,
    pub signed: String,
    pub db_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractRow {
    pub code: String,
    pub name: String,
    pub exchange: String,
    pub category: String,
    pub reference: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractCatalogRow {
    pub region: String,
    pub security_type: String,
    pub code: String,
    pub exchange: String,
    pub name: String,
    pub category: String,
    pub currency: String,
    pub reference: Option<f64>,
    pub limit_up: Option<f64>,
    pub limit_down: Option<f64>,
    pub day_trade: String,
    pub margin_loan_ratio: Option<f64>,
    pub short_margin_ratio: Option<f64>,
    pub margin_shortable: i64,
    pub sbl_shortable: i64,
    pub disposition_level: i64,
    pub attention_flag: i64,
    pub etf_constituent: i64,
    pub trading_suspended: i64,
    pub industry_l1: String,
    pub industry_l2: String,
    pub fund_category: String,
    pub fund_sponsor: String,
    pub expense_ratio: Option<f64>,
    pub dividend_frequency: String,
    pub update_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfitLossRow {
    pub dedup_key: String,
    pub date: String,
    pub code: String,
    pub quantity: i64,
    pub price: f64,
    pub pnl: f64,
    pub pr_ratio: f64,
    pub cond: String,
    pub dseq: String,
    pub seqno: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfitLossDetailRow {
    pub buy_date: String,
    pub code: String,
    pub quantity: i64,
    pub buy_price: f64,
    pub cost: f64,
    pub fee: f64,
    pub tax: f64,
    pub ex_dividend_amt: f64,
    pub interest: f64,
    pub dseq: String,
    pub trade_type: String,
    pub cond: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfitLossSummaryRow {
    pub begin_date: String,
    pub end_date: String,
    pub code: String,
    pub cond: String,
    pub quantity: i64,
    pub entry_price: f64,
    pub cover_price: f64,
    pub entry_cost: f64,
    pub cover_cost: f64,
    pub buy_cost: f64,
    pub sell_cost: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionRow {
    pub code: String,
    pub cond: String,
    pub direction: String,
    pub quantity: i64,
    pub avg_price: f64,
    pub last_price: f64,
    pub pnl: f64,
    pub yd_quantity: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionDetailRow {
    pub code: String,
    pub buy_date: String,
    pub quantity: i64,
    pub cost: f64,
    pub market_value: f64,
    pub pnl: f64,
    pub fee: f64,
    pub ex_dividends: f64,
    pub interest: f64,
    pub dseq: String,
    pub cond: String,
    pub direction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementRow {
    pub t_day: i64,
    pub date: String,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradingLimitsRow {
    pub snapshot_date: String,
    pub trading_limit: i64,
    pub trading_used: i64,
    pub trading_available: i64,
    pub margin_limit: i64,
    pub margin_used: i64,
    pub margin_available: i64,
    pub short_limit: i64,
    pub short_used: i64,
    pub short_available: i64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketSnapshotRow {
    pub region: String,
    pub security_type: String,
    pub code: String,
    pub exchange: String,
    pub ts: i64,
    pub trade_date: String,
    pub session: String,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub reference: Option<f64>,
    pub change_price: Option<f64>,
    pub change_rate: Option<f64>,
    pub change_type: String,
    pub average_price: Option<f64>,
    pub volume: Option<i64>,
    pub total_volume: Option<i64>,
    pub amount: Option<f64>,
    pub total_amount: Option<f64>,
    pub yesterday_volume: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub buy_price: Option<f64>,
    pub buy_volume: Option<f64>,
    pub sell_price: Option<f64>,
    pub sell_volume: Option<f64>,
    pub ext_close: Option<f64>,
    pub ext_high: Option<f64>,
    pub ext_low: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyQuoteRow {
    pub trade_date: String,
    pub code: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
    pub transactions: i64,
    pub amount: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KBarRow {
    pub region: String,
    pub code: String,
    pub ts: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
    pub amount: f64,
    pub session: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PunishRow {
    pub code: String,
    pub start_date: String,
    pub end_date: String,
    pub announced_date: String,
    pub interval: String,
    pub unit_limit: Option<f64>,
    pub total_limit: Option<f64>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoticeRow {
    pub code: String,
    pub announced_date: String,
    pub close: Option<f64>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditEnquireRow {
    pub code: String,
    pub update_time: String,
    pub system: String,
    pub margin_unit: i64,
    pub short_unit: i64,
    pub margin_loan_ratio: i64,
    pub short_margin_ratio: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortStockSourceRow {
    pub code: String,
    pub short_stock_source: i64,
    pub ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerSnapshotRow {
    pub scanner_type: String,
    pub trade_date: String,
    pub rank_pos: i64,
    pub code: String,
    pub name: String,
    pub ts: i64,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub price_range: Option<f64>,
    pub change_price: Option<f64>,
    pub average_price: Option<f64>,
    pub total_volume: Option<i64>,
    pub total_amount: Option<i64>,
    pub yesterday_volume: Option<i64>,
    pub volume_ratio: Option<f64>,
    pub bid_volumes: Option<i64>,
    pub ask_volumes: Option<i64>,
    pub rank_value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexComponentRow {
    pub index_code: String,
    pub code: String,
    pub category: String,
    pub price: Option<f64>,
    pub reference: Option<f64>,
    pub price_chg: Option<f64>,
    pub pct_chg: Option<f64>,
    pub points: Option<f64>,
    pub reference_weight_ppm: Option<i64>,
    pub total_amount: Option<i64>,
    pub amount_share_bps: Option<i64>,
    pub trading_status: String,
    pub calculated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexIndustryGroupRow {
    pub index_code: String,
    pub category: String,
    pub name: String,
    pub item_count: i64,
    pub equal_weight_pct_chg: Option<f64>,
    pub weighted_pct_chg: Option<f64>,
    pub points: Option<f64>,
    pub reference_weight_ppm: Option<i64>,
    pub total_amount: Option<i64>,
    pub amount_share_bps: Option<i64>,
    pub advance_count: i64,
    pub decline_count: i64,
    pub unchanged_count: i64,
    pub breadth_bps: i64,
    pub calculated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamSignalRow {
    pub received_at: String,
    pub scanner_id: String,
    pub exchange: String,
    pub code: String,
    pub close: Option<f64>,
    pub pct_chg: Option<f64>,
    pub volume: Option<i64>,
    pub extra_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchlistRow {
    pub id: i64,
    pub name: String,
    pub sort_order: i64,
    pub item_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchlistItemRow {
    pub watchlist_id: i64,
    pub region: String,
    pub security_type: String,
    pub code: String,
    pub note: String,
    pub sort_order: i64,
    pub added_at: String,
}

const CORE_SCHEMA_SQL: &str = r"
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
";

const EXTENDED_SCHEMA_SQL: &str = r"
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
";

const DEFAULT_WATCHLIST_SEEDS: &[(&str, &str, &str, &str)] = &[
    ("TW", "IND", "IX0001", "加權指數"),
    ("TW", "IND", "IX0043", "櫃買指數"),
    ("TW", "STK", "2330", "台積電"),
    ("TW", "STK", "0050", "元大台灣50"),
    ("US", "IND", "NDX", "NASDAQ 100"),
    ("US", "STK", "AAPL", "Apple"),
];

/// SQLite WAL local cache storage with serialized write lock.
#[derive(Clone)]
pub struct Storage {
    db_path: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

impl Storage {
    /// Initializes SQLite WAL storage at `db_path`, creating parent directories and all 25 tables.
    pub fn new(db_path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = db_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let storage = Self {
            db_path: path,
            write_lock: Arc::new(Mutex::new(())),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn connect(&self) -> Result<Connection, StorageError> {
        let con = Connection::open(&self.db_path)?;
        con.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 30000;
             PRAGMA foreign_keys = ON;",
        )?;
        Ok(con)
    }

    fn lock_write(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn init_schema(&self) -> Result<(), StorageError> {
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute_batch(CORE_SCHEMA_SQL)?;
        con.execute_batch(EXTENDED_SCHEMA_SQL)?;

        let wl_cnt: i64 = con.query_row("SELECT COUNT(*) FROM watchlists", [], |r| r.get(0))?;
        if wl_cnt == 0 {
            let now = taipei_now_iso();
            con.execute(
                "INSERT INTO watchlists(name, sort_order, created_at, updated_at) VALUES (?1, 0, ?2, ?3)",
                params!["核心觀察", now, now],
            )?;
            let wl_id = con.last_insert_rowid();
            let mut stmt = con.prepare(
                "INSERT OR IGNORE INTO watchlist_items\
                 (watchlist_id, region, security_type, code, note, sort_order, added_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for (idx, (region, sec_type, code, note)) in DEFAULT_WATCHLIST_SEEDS.iter().enumerate() {
                let sort_order = i64::try_from(idx).unwrap_or(0);
                stmt.execute(params![wl_id, region, sec_type, code, note, sort_order, now])?;
            }
        }
        Ok(())
    }

    // ---------------- Meta ----------------
    pub fn set_meta_pairs(&self, pairs: &[(&str, &str)]) -> Result<(), StorageError> {
        if pairs.is_empty() {
            return Ok(());
        }
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO meta(key, value) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?;
            for (k, v) in pairs {
                stmt.execute(params![k, v])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.set_meta_pairs(&[(key, value)])
    }

    pub fn get_meta(&self) -> Result<HashMap<String, String>, StorageError> {
        let con = self.connect()?;
        let mut stmt = con.prepare("SELECT key, value FROM meta")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut map = HashMap::new();
        for pair in rows {
            let (k, v) = pair?;
            map.insert(k, v);
        }
        Ok(map)
    }

    // ---------------- Date-range gap calculation ----------------
    pub fn missing_date_ranges(
        &self,
        begin_date: &str,
        end_date: &str,
        require_details: bool,
        force: bool,
        recent_buffer_days: i64,
    ) -> Result<Vec<(String, String)>, StorageError> {
        let start = NaiveDate::parse_from_str(begin_date, "%Y-%m-%d")
            .map_err(|_| StorageError::InvalidDateRange)?;
        let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
            .map_err(|_| StorageError::InvalidDateRange)?;
        if start > end {
            return Err(StorageError::InvalidDateRange);
        }

        if force {
            return Ok(split_chunk(start, end, MAX_CHUNK_DAYS));
        }

        let safe_cutoff = taipei_today() - Duration::days(recent_buffer_days);
        let con = self.connect()?;
        let sql = if require_details {
            "SELECT begin_date, end_date FROM sync_ranges WHERE with_details = 1"
        } else {
            "SELECT begin_date, end_date FROM sync_ranges"
        };
        let mut stmt = con.prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;

        let mut covered: Vec<(NaiveDate, NaiveDate)> = Vec::new();
        for pair in rows {
            let (bs, es) = pair?;
            if let (Ok(cs), Ok(ce_raw)) = (
                NaiveDate::parse_from_str(&bs, "%Y-%m-%d"),
                NaiveDate::parse_from_str(&es, "%Y-%m-%d"),
            ) {
                let ce = ce_raw.min(safe_cutoff);
                if cs <= ce {
                    covered.push((cs, ce));
                }
            }
        }

        let gaps = subtract_intervals((start, end), &covered);
        let mut out = Vec::new();
        for (gs, ge) in gaps {
            out.extend(split_chunk(gs, ge, MAX_CHUNK_DAYS));
        }
        Ok(out)
    }

    pub fn record_sync_range(
        &self,
        begin_date: &str,
        end_date: &str,
        record_count: i64,
        with_details: bool,
    ) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute(
            "INSERT INTO sync_ranges(begin_date, end_date, record_count, with_details, synced_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                begin_date,
                end_date,
                record_count,
                i64::from(with_details),
                now
            ],
        )?;
        Ok(())
    }

    pub fn get_cache_stats(&self) -> Result<CacheStats, StorageError> {
        let con = self.connect()?;
        let (pl_cnt, min_d, max_d, detail_cnt): (i64, String, String, i64) = con.query_row(
            "SELECT COUNT(*), COALESCE(MIN(date), ''), COALESCE(MAX(date), ''), \
             COALESCE(SUM(CASE WHEN details_fetched = 1 THEN 1 ELSE 0 END), 0) \
             FROM profit_loss",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;

        let count_of = |table: &str| -> Result<i64, StorageError> {
            let q = format!("SELECT COUNT(*) FROM {table}");
            Ok(con.query_row(&q, [], |r| r.get(0))?)
        };

        let meta = self.get_meta()?;
        Ok(CacheStats {
            profit_loss_count: pl_cnt,
            profit_loss_detail_count: detail_cnt,
            min_date: min_d,
            max_date: max_d,
            positions_count: count_of("positions")?,
            position_details_count: count_of("position_details")?,
            contracts_count: count_of("contracts")?,
            catalog_count: count_of("contract_catalog")?,
            snapshots_count: count_of("market_snapshots")?,
            daily_quotes_count: count_of("daily_quotes")?,
            kbars_count: count_of("kbars")?,
            punish_count: count_of("regulatory_punish")?,
            notice_count: count_of("regulatory_notice")?,
            index_components_count: count_of("index_components_snapshot")?,
            watchlists_count: count_of("watchlists")?,
            last_sync_at: meta.get("last_sync_at").cloned().unwrap_or_default(),
            last_balance: meta.get("last_balance").cloned().unwrap_or_default(),
            last_balance_date: meta.get("last_balance_date").cloned().unwrap_or_default(),
            last_usage_mb: meta.get("last_usage_mb").cloned().unwrap_or_default(),
            last_usage_limit_mb: meta.get("last_usage_limit_mb").cloned().unwrap_or_default(),
            last_usage_connections: meta
                .get("last_usage_connections")
                .cloned()
                .unwrap_or_default(),
            signed: meta.get("signed").cloned().unwrap_or_default(),
            db_path: self.db_path.to_string_lossy().into_owned(),
        })
    }

    // ---------------- Contracts ----------------
    pub fn get_missing_contract_codes(&self, codes: &[String]) -> Result<Vec<String>, StorageError> {
        let mut unique: Vec<String> = codes
            .iter()
            .map(|c| c.trim().to_uppercase())
            .filter(|c| !c.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        unique.sort();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let con = self.connect()?;
        let mut existing: HashSet<String> = HashSet::new();
        let mut stmt = con.prepare("SELECT code FROM contracts WHERE code = ?1")?;
        for code in &unique {
            if stmt.query_row(params![code], |r| r.get::<_, String>(0)).optional()?.is_some() {
                existing.insert(code.clone());
            }
        }
        Ok(unique.into_iter().filter(|c| !existing.contains(c)).collect())
    }

    pub fn get_tracked_tw_stock_codes(&self) -> Result<Vec<String>, StorageError> {
        let con = self.connect()?;
        let mut stmt = con.prepare(
            "SELECT code FROM positions \
             UNION \
             SELECT code FROM watchlist_items WHERE region = 'TW' AND security_type = 'STK' \
             ORDER BY code",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn upsert_contracts(&self, rows: &[ContractRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO contracts(code, name, exchange, category, reference, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(code) DO UPDATE SET \
                 name = excluded.name, exchange = excluded.exchange, \
                 category = excluded.category, reference = excluded.reference, \
                 updated_at = excluded.updated_at",
            )?;
            for r in rows {
                stmt.execute(params![r.code, r.name, r.exchange, r.category, r.reference, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_contract_catalog(&self, rows: &[ContractCatalogRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO contract_catalog(
                    region, security_type, code, exchange, name, category, currency,
                    reference, limit_up, limit_down, day_trade, margin_loan_ratio,
                    short_margin_ratio, margin_shortable, sbl_shortable,
                    disposition_level, attention_flag, etf_constituent, trading_suspended,
                    industry_l1, industry_l2, fund_category, fund_sponsor,
                    expense_ratio, dividend_frequency, update_date, updated_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27
                )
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
                    updated_at = excluded.updated_at",
            )?;
            let mut tw_stmt = tx.prepare(
                "INSERT INTO contracts(code, name, exchange, category, reference, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(code) DO UPDATE SET \
                 name = excluded.name, exchange = excluded.exchange, \
                 category = excluded.category, reference = excluded.reference, \
                 updated_at = excluded.updated_at",
            )?;

            for r in rows {
                stmt.execute(params![
                    r.region,
                    r.security_type,
                    r.code,
                    r.exchange,
                    r.name,
                    r.category,
                    r.currency,
                    r.reference,
                    r.limit_up,
                    r.limit_down,
                    r.day_trade,
                    r.margin_loan_ratio,
                    r.short_margin_ratio,
                    r.margin_shortable,
                    r.sbl_shortable,
                    r.disposition_level,
                    r.attention_flag,
                    r.etf_constituent,
                    r.trading_suspended,
                    r.industry_l1,
                    r.industry_l2,
                    r.fund_category,
                    r.fund_sponsor,
                    r.expense_ratio,
                    r.dividend_frequency,
                    r.update_date,
                    now
                ])?;

                if r.region == "TW" && r.security_type == "STK" {
                    let display_name = if r.name.is_empty() { &r.code } else { &r.name };
                    tw_stmt.execute(params![
                        r.code,
                        display_name,
                        r.exchange,
                        r.category,
                        r.reference,
                        now
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---------------- Profit & Loss ----------------
    pub fn upsert_profit_loss_batch(
        &self,
        items: &[ProfitLossRow],
    ) -> Result<Vec<(i64, bool)>, StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        let mut results = Vec::with_capacity(items.len());
        {
            let mut upsert = tx.prepare(
                "INSERT INTO profit_loss(
                    dedup_key, date, code, quantity, price, pnl, pr_ratio,
                    cond, dseq, seqno, details_fetched, synced_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11)
                ON CONFLICT(dedup_key) DO UPDATE SET
                    quantity = excluded.quantity,
                    price = excluded.price,
                    pnl = excluded.pnl,
                    pr_ratio = excluded.pr_ratio,
                    synced_at = excluded.synced_at",
            )?;
            let mut select =
                tx.prepare("SELECT id, details_fetched FROM profit_loss WHERE dedup_key = ?1")?;

            for item in items {
                upsert.execute(params![
                    item.dedup_key,
                    item.date,
                    item.code,
                    item.quantity,
                    item.price,
                    item.pnl,
                    item.pr_ratio,
                    item.cond,
                    item.dseq,
                    item.seqno,
                    now
                ])?;
                let (id, fetched): (i64, i64) =
                    select.query_row(params![item.dedup_key], |r| Ok((r.get(0)?, r.get(1)?)))?;
                results.push((id, fetched != 0));
            }
        }
        tx.commit()?;
        Ok(results)
    }

    pub fn replace_profit_loss_details(
        &self,
        pl_id: i64,
        details: &[ProfitLossDetailRow],
    ) -> Result<(), StorageError> {
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute("DELETE FROM profit_loss_details WHERE pl_id = ?1", params![pl_id])?;
        if !details.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO profit_loss_details(
                    pl_id, buy_date, code, quantity, buy_price, cost, fee, tax,
                    ex_dividend_amt, interest, dseq, trade_type, cond
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for d in details {
                stmt.execute(params![
                    pl_id,
                    d.buy_date,
                    d.code,
                    d.quantity,
                    d.buy_price,
                    d.cost,
                    d.fee,
                    d.tax,
                    d.ex_dividend_amt,
                    d.interest,
                    d.dseq,
                    d.trade_type,
                    d.cond
                ])?;
            }
        }
        tx.execute(
            "UPDATE profit_loss SET details_fetched = 1 WHERE id = ?1",
            params![pl_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn replace_profit_loss_summaries(
        &self,
        begin_date: &str,
        end_date: &str,
        rows: &[ProfitLossSummaryRow],
    ) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute(
            "DELETE FROM profit_loss_summaries WHERE begin_date = ?1 AND end_date = ?2",
            params![begin_date, end_date],
        )?;
        if !rows.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO profit_loss_summaries(
                    begin_date, end_date, code, cond, quantity, entry_price, cover_price,
                    entry_cost, cover_cost, buy_cost, sell_cost, pnl, pnl_pct, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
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
                    updated_at = excluded.updated_at",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.begin_date,
                    r.end_date,
                    r.code,
                    r.cond,
                    r.quantity,
                    r.entry_price,
                    r.cover_price,
                    r.entry_cost,
                    r.cover_cost,
                    r.buy_cost,
                    r.sell_cost,
                    r.pnl,
                    r.pnl_pct,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---------------- Positions / Settlements / Limits / Snapshots ----------------
    pub fn replace_positions(
        &self,
        positions: &[PositionRow],
        details: &[PositionDetailRow],
    ) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute("DELETE FROM positions", [])?;
        tx.execute("DELETE FROM position_details", [])?;
        if !positions.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO positions(
                    code, cond, direction, quantity, avg_price, last_price,
                    pnl, yd_quantity, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for p in positions {
                stmt.execute(params![
                    p.code,
                    p.cond,
                    p.direction,
                    p.quantity,
                    p.avg_price,
                    p.last_price,
                    p.pnl,
                    p.yd_quantity,
                    now
                ])?;
            }
        }
        if !details.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO position_details(
                    code, buy_date, quantity, cost, market_value, pnl,
                    fee, ex_dividends, interest, dseq, cond, direction, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for d in details {
                stmt.execute(params![
                    d.code,
                    d.buy_date,
                    d.quantity,
                    d.cost,
                    d.market_value,
                    d.pnl,
                    d.fee,
                    d.ex_dividends,
                    d.interest,
                    d.dseq,
                    d.cond,
                    d.direction,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_settlements(&self, settlements: &[SettlementRow]) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute("DELETE FROM settlements", [])?;
        if !settlements.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO settlements(t_day, date, amount, updated_at) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for s in settlements {
                stmt.execute(params![s.t_day, s.date, s.amount, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_trading_limits(&self, row: &TradingLimitsRow) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute(
            "INSERT INTO trading_limits_snapshots(
                snapshot_date, trading_limit, trading_used, trading_available,
                margin_limit, margin_used, margin_available,
                short_limit, short_used, short_available, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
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
                updated_at = excluded.updated_at",
            params![
                row.snapshot_date,
                row.trading_limit,
                row.trading_used,
                row.trading_available,
                row.margin_limit,
                row.margin_used,
                row.margin_available,
                row.short_limit,
                row.short_used,
                row.short_available,
                now
            ],
        )?;
        Ok(())
    }

    pub fn get_latest_trading_limits(&self) -> Result<Option<TradingLimitsRow>, StorageError> {
        let con = self.connect()?;
        let row = con
            .query_row(
                "SELECT snapshot_date, trading_limit, trading_used, trading_available,
                        margin_limit, margin_used, margin_available,
                        short_limit, short_used, short_available, updated_at
                 FROM trading_limits_snapshots
                 ORDER BY snapshot_date DESC
                 LIMIT 1",
                [],
                |r| {
                    Ok(TradingLimitsRow {
                        snapshot_date: r.get(0)?,
                        trading_limit: r.get(1)?,
                        trading_used: r.get(2)?,
                        trading_available: r.get(3)?,
                        margin_limit: r.get(4)?,
                        margin_used: r.get(5)?,
                        margin_available: r.get(6)?,
                        short_limit: r.get(7)?,
                        short_used: r.get(8)?,
                        short_available: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn upsert_account_snapshot(
        &self,
        snapshot_date: &str,
        acc_balance: Option<f64>,
        total_cost: f64,
        total_market_value: f64,
        total_unrealized_pnl: f64,
        total_ex_dividends: f64,
    ) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute(
            "INSERT INTO account_snapshots(
                snapshot_date, acc_balance, total_cost, total_market_value,
                total_unrealized_pnl, total_ex_dividends, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(snapshot_date) DO UPDATE SET
                acc_balance = excluded.acc_balance,
                total_cost = excluded.total_cost,
                total_market_value = excluded.total_market_value,
                total_unrealized_pnl = excluded.total_unrealized_pnl,
                total_ex_dividends = excluded.total_ex_dividends,
                updated_at = excluded.updated_at",
            params![
                snapshot_date,
                acc_balance,
                total_cost,
                total_market_value,
                total_unrealized_pnl,
                total_ex_dividends,
                now
            ],
        )?;
        Ok(())
    }

    // ---------------- Watchlists CRUD ----------------
    pub fn list_watchlists(&self) -> Result<Vec<WatchlistRow>, StorageError> {
        let con = self.connect()?;
        let mut stmt = con.prepare(
            "SELECT w.id, w.name, w.sort_order, COUNT(i.code) AS item_count
             FROM watchlists w
             LEFT JOIN watchlist_items i ON i.watchlist_id = w.id
             GROUP BY w.id, w.name, w.sort_order
             ORDER BY w.sort_order ASC, w.id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WatchlistRow {
                id: r.get(0)?,
                name: r.get(1)?,
                sort_order: r.get(2)?,
                item_count: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn create_watchlist(&self, name: &str) -> Result<WatchlistRow, StorageError> {
        let cleaned = name.trim();
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let con = self.connect()?;
        let max_order: i64 =
            con.query_row("SELECT COALESCE(MAX(sort_order), -1) FROM watchlists", [], |r| {
                r.get(0)
            })?;
        let res = con.execute(
            "INSERT INTO watchlists(name, sort_order, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![cleaned, max_order + 1, now, now],
        );
        if let Err(rusqlite::Error::SqliteFailure(err, _)) = res {
            if err.code == rusqlite::ErrorCode::ConstraintViolation {
                return Err(StorageError::DuplicateWatchlist(cleaned.to_string()));
            }
            return Err(StorageError::Sqlite(rusqlite::Error::SqliteFailure(err, None)));
        }
        res?;
        Ok(WatchlistRow {
            id: con.last_insert_rowid(),
            name: cleaned.to_string(),
            sort_order: max_order + 1,
            item_count: 0,
        })
    }

    pub fn rename_watchlist(&self, watchlist_id: i64, name: &str) -> Result<WatchlistRow, StorageError> {
        let cleaned = name.trim();
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let con = self.connect()?;
        let sort_order: Option<i64> = con
            .query_row(
                "SELECT sort_order FROM watchlists WHERE id = ?1",
                params![watchlist_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(sort_order) = sort_order else {
            return Err(StorageError::WatchlistNotFound(watchlist_id));
        };
        let res = con.execute(
            "UPDATE watchlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![cleaned, now, watchlist_id],
        );
        if let Err(rusqlite::Error::SqliteFailure(err, _)) = res {
            if err.code == rusqlite::ErrorCode::ConstraintViolation {
                return Err(StorageError::DuplicateWatchlist(cleaned.to_string()));
            }
            return Err(StorageError::Sqlite(rusqlite::Error::SqliteFailure(err, None)));
        }
        res?;
        let item_count: i64 = con.query_row(
            "SELECT COUNT(*) FROM watchlist_items WHERE watchlist_id = ?1",
            params![watchlist_id],
            |r| r.get(0),
        )?;
        Ok(WatchlistRow {
            id: watchlist_id,
            name: cleaned.to_string(),
            sort_order,
            item_count,
        })
    }

    pub fn delete_watchlist(&self, watchlist_id: i64) -> Result<bool, StorageError> {
        let _guard = self.lock_write();
        let con = self.connect()?;
        let affected = con.execute("DELETE FROM watchlists WHERE id = ?1", params![watchlist_id])?;
        Ok(affected > 0)
    }

    pub fn list_watchlist_items(&self, watchlist_id: i64) -> Result<Vec<WatchlistItemRow>, StorageError> {
        let con = self.connect()?;
        let mut stmt = con.prepare(
            "SELECT watchlist_id, region, security_type, code, note, sort_order, added_at
             FROM watchlist_items
             WHERE watchlist_id = ?1
             ORDER BY sort_order ASC, added_at ASC",
        )?;
        let rows = stmt.query_map(params![watchlist_id], |r| {
            Ok(WatchlistItemRow {
                watchlist_id: r.get(0)?,
                region: r.get(1)?,
                security_type: r.get(2)?,
                code: r.get(3)?,
                note: r.get(4)?,
                sort_order: r.get(5)?,
                added_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn add_watchlist_item(
        &self,
        watchlist_id: i64,
        code: &str,
        region: &str,
        security_type: &str,
        note: &str,
    ) -> Result<WatchlistItemRow, StorageError> {
        let now = taipei_now_iso();
        let norm_code = code.trim().to_uppercase();
        let norm_region = region.trim().to_uppercase();
        let norm_sec = security_type.trim().to_uppercase();
        let norm_note = note.trim().to_string();

        let _guard = self.lock_write();
        let con = self.connect()?;
        let exists: Option<i64> = con
            .query_row(
                "SELECT 1 FROM watchlists WHERE id = ?1",
                params![watchlist_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::WatchlistNotFound(watchlist_id));
        }

        let max_order: i64 = con.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) FROM watchlist_items WHERE watchlist_id = ?1",
            params![watchlist_id],
            |r| r.get(0),
        )?;
        con.execute(
            "INSERT INTO watchlist_items(watchlist_id, region, security_type, code, note, sort_order, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(watchlist_id, region, security_type, code) DO UPDATE SET note = excluded.note",
            params![
                watchlist_id,
                norm_region,
                norm_sec,
                norm_code,
                norm_note,
                max_order + 1,
                now
            ],
        )?;
        con.execute(
            "UPDATE watchlists SET updated_at = ?1 WHERE id = ?2",
            params![now, watchlist_id],
        )?;

        Ok(WatchlistItemRow {
            watchlist_id,
            region: norm_region,
            security_type: norm_sec,
            code: norm_code,
            note: norm_note,
            sort_order: max_order + 1,
            added_at: now,
        })
    }

    pub fn remove_watchlist_item(
        &self,
        watchlist_id: i64,
        code: &str,
        region: Option<&str>,
        security_type: Option<&str>,
    ) -> Result<usize, StorageError> {
        let now = taipei_now_iso();
        let norm_code = code.trim().to_uppercase();
        let reg_opt = region.map(str::trim).filter(|s| !s.is_empty()).map(str::to_uppercase);
        let sec_opt = security_type
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_uppercase);

        let _guard = self.lock_write();
        let con = self.connect()?;
        let removed = match (reg_opt, sec_opt) {
            (Some(reg), Some(sec)) => con.execute(
                "DELETE FROM watchlist_items WHERE watchlist_id = ?1 AND region = ?2 AND security_type = ?3 AND code = ?4",
                params![watchlist_id, reg, sec, norm_code],
            )?,
            (Some(reg), None) => con.execute(
                "DELETE FROM watchlist_items WHERE watchlist_id = ?1 AND region = ?2 AND code = ?3",
                params![watchlist_id, reg, norm_code],
            )?,
            _ => con.execute(
                "DELETE FROM watchlist_items WHERE watchlist_id = ?1 AND code = ?2",
                params![watchlist_id, norm_code],
            )?,
        };
        con.execute(
            "UPDATE watchlists SET updated_at = ?1 WHERE id = ?2",
            params![now, watchlist_id],
        )?;
        Ok(removed)
    }

    // ---------------- Market / K-Bars / Regulatory / Credit / Scanners / Index ----------------
    pub fn upsert_market_snapshots(&self, rows: &[MarketSnapshotRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO market_snapshots(
                    region, security_type, code, exchange, ts, trade_date, session,
                    open, high, low, close, reference, change_price, change_rate,
                    change_type, average_price, volume, total_volume, amount, total_amount,
                    yesterday_volume, volume_ratio, buy_price, buy_volume, sell_price,
                    sell_volume, ext_close, ext_high, ext_low, updated_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
                )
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
                    updated_at = excluded.updated_at",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.region,
                    r.security_type,
                    r.code,
                    r.exchange,
                    r.ts,
                    r.trade_date,
                    r.session,
                    r.open,
                    r.high,
                    r.low,
                    r.close,
                    r.reference,
                    r.change_price,
                    r.change_rate,
                    r.change_type,
                    r.average_price,
                    r.volume,
                    r.total_volume,
                    r.amount,
                    r.total_amount,
                    r.yesterday_volume,
                    r.volume_ratio,
                    r.buy_price,
                    r.buy_volume,
                    r.sell_price,
                    r.sell_volume,
                    r.ext_close,
                    r.ext_high,
                    r.ext_low,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_daily_quotes(&self, rows: &[DailyQuoteRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO daily_quotes(
                    trade_date, code, open, high, low, close, volume, transactions, amount, synced_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(trade_date, code) DO UPDATE SET
                    open = excluded.open,
                    high = excluded.high,
                    low = excluded.low,
                    close = excluded.close,
                    volume = excluded.volume,
                    transactions = excluded.transactions,
                    amount = excluded.amount,
                    synced_at = excluded.synced_at",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.trade_date,
                    r.code,
                    r.open,
                    r.high,
                    r.low,
                    r.close,
                    r.volume,
                    r.transactions,
                    r.amount,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_kbars(&self, rows: &[KBarRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO kbars(region, code, ts, open, high, low, close, volume, amount, session)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(region, code, ts) DO UPDATE SET
                     open = excluded.open,
                     high = excluded.high,
                     low = excluded.low,
                     close = excluded.close,
                     volume = excluded.volume,
                     amount = excluded.amount,
                     session = excluded.session",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.region, r.code, r.ts, r.open, r.high, r.low, r.close, r.volume, r.amount,
                    r.session
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_regulatory_punish(&self, rows: &[PunishRow]) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute("DELETE FROM regulatory_punish", [])?;
        if !rows.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO regulatory_punish(
                    code, start_date, end_date, announced_date, interval,
                    unit_limit, total_limit, description, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.code,
                    r.start_date,
                    r.end_date,
                    r.announced_date,
                    r.interval,
                    r.unit_limit,
                    r.total_limit,
                    r.description,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_regulatory_notice(&self, rows: &[NoticeRow]) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute("DELETE FROM regulatory_notice", [])?;
        if !rows.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO regulatory_notice(
                    code, announced_date, close, reason, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for r in rows {
                stmt.execute(params![r.code, r.announced_date, r.close, r.reason, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_credit_enquires(&self, rows: &[CreditEnquireRow]) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO credit_enquires(
                    code, update_time, system, margin_unit, short_unit,
                    margin_loan_ratio, short_margin_ratio, synced_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(code) DO UPDATE SET
                    update_time = excluded.update_time,
                    system = excluded.system,
                    margin_unit = excluded.margin_unit,
                    short_unit = excluded.short_unit,
                    margin_loan_ratio = excluded.margin_loan_ratio,
                    short_margin_ratio = excluded.short_margin_ratio,
                    synced_at = excluded.synced_at",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.code,
                    r.update_time,
                    r.system,
                    r.margin_unit,
                    r.short_unit,
                    r.margin_loan_ratio,
                    r.short_margin_ratio,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_short_stock_sources(
        &self,
        rows: &[ShortStockSourceRow],
    ) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO short_stock_sources(code, short_stock_source, ts, synced_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(code) DO UPDATE SET
                     short_stock_source = excluded.short_stock_source,
                     ts = excluded.ts,
                     synced_at = excluded.synced_at",
            )?;
            for r in rows {
                stmt.execute(params![r.code, r.short_stock_source, r.ts, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_scanner_snapshot(
        &self,
        scanner_type: &str,
        trade_date: &str,
        rows: &[ScannerSnapshotRow],
    ) -> Result<(), StorageError> {
        let now = taipei_now_iso();
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute(
            "DELETE FROM scanner_snapshots WHERE scanner_type = ?1 AND trade_date = ?2",
            params![scanner_type, trade_date],
        )?;
        if !rows.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO scanner_snapshots(
                    scanner_type, trade_date, rank_pos, code, name, ts,
                    open, high, low, close, price_range, change_price, average_price,
                    total_volume, total_amount, yesterday_volume, volume_ratio,
                    bid_volumes, ask_volumes, rank_value, synced_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21
                )",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.scanner_type,
                    r.trade_date,
                    r.rank_pos,
                    r.code,
                    r.name,
                    r.ts,
                    r.open,
                    r.high,
                    r.low,
                    r.close,
                    r.price_range,
                    r.change_price,
                    r.average_price,
                    r.total_volume,
                    r.total_amount,
                    r.yesterday_volume,
                    r.volume_ratio,
                    r.bid_volumes,
                    r.ask_volumes,
                    r.rank_value,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_index_components(
        &self,
        index_code: &str,
        entries: &[IndexComponentRow],
        groups: &[IndexIndustryGroupRow],
    ) -> Result<(), StorageError> {
        let _guard = self.lock_write();
        let mut con = self.connect()?;
        let tx = con.transaction()?;
        tx.execute(
            "DELETE FROM index_components_snapshot WHERE index_code = ?1",
            params![index_code],
        )?;
        tx.execute(
            "DELETE FROM index_industry_groups WHERE index_code = ?1",
            params![index_code],
        )?;
        if !entries.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO index_components_snapshot(
                    index_code, code, category, price, reference, price_chg, pct_chg,
                    points, reference_weight_ppm, total_amount, amount_share_bps,
                    trading_status, calculated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for r in entries {
                stmt.execute(params![
                    r.index_code,
                    r.code,
                    r.category,
                    r.price,
                    r.reference,
                    r.price_chg,
                    r.pct_chg,
                    r.points,
                    r.reference_weight_ppm,
                    r.total_amount,
                    r.amount_share_bps,
                    r.trading_status,
                    r.calculated_at
                ])?;
            }
        }
        if !groups.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO index_industry_groups(
                    index_code, category, name, item_count, equal_weight_pct_chg,
                    weighted_pct_chg, points, reference_weight_ppm, total_amount,
                    amount_share_bps, advance_count, decline_count, unchanged_count,
                    breadth_bps, calculated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            for g in groups {
                stmt.execute(params![
                    g.index_code,
                    g.category,
                    g.name,
                    g.item_count,
                    g.equal_weight_pct_chg,
                    g.weighted_pct_chg,
                    g.points,
                    g.reference_weight_ppm,
                    g.total_amount,
                    g.amount_share_bps,
                    g.advance_count,
                    g.decline_count,
                    g.unchanged_count,
                    g.breadth_bps,
                    g.calculated_at
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn append_stream_signal(
        &self,
        row: &StreamSignalRow,
        max_rows: i64,
    ) -> Result<(), StorageError> {
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute(
            "INSERT INTO stream_signals_log(
                received_at, scanner_id, exchange, code, close, pct_chg, volume, extra_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                row.received_at,
                row.scanner_id,
                row.exchange,
                row.code,
                row.close,
                row.pct_chg,
                row.volume,
                row.extra_json
            ],
        )?;
        con.execute(
            "DELETE FROM stream_signals_log WHERE id NOT IN \
             (SELECT id FROM stream_signals_log ORDER BY id DESC LIMIT ?1)",
            params![max_rows],
        )?;
        Ok(())
    }

    pub fn clear_all_cache(&self) -> Result<(), StorageError> {
        let _guard = self.lock_write();
        let con = self.connect()?;
        con.execute_batch(
            "DELETE FROM profit_loss_details;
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
             DELETE FROM meta;",
        )?;
        Ok(())
    }
}

fn split_chunk(start: NaiveDate, end: NaiveDate, max_days: i64) -> Vec<(String, String)> {
    let mut chunks = Vec::new();
    let mut cur = start;
    while cur <= end {
        let nxt = (cur + Duration::days(max_days - 1)).min(end);
        chunks.push((
            cur.format("%Y-%m-%d").to_string(),
            nxt.format("%Y-%m-%d").to_string(),
        ));
        cur = nxt + Duration::days(1);
    }
    chunks
}

fn subtract_intervals(
    target: (NaiveDate, NaiveDate),
    covered: &[(NaiveDate, NaiveDate)],
) -> Vec<(NaiveDate, NaiveDate)> {
    if covered.is_empty() {
        return vec![target];
    }
    let mut sorted = covered.to_vec();
    sorted.sort_unstable();

    let mut merged: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for (s, e) in sorted {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 + Duration::days(1) {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }

    let mut gaps = Vec::new();
    let (mut cur, end) = target;
    for (s, e) in merged {
        if e < cur {
            continue;
        }
        if s > end {
            break;
        }
        if s > cur {
            gaps.push((cur, end.min(s - Duration::days(1))));
        }
        cur = cur.max(e + Duration::days(1));
        if cur > end {
            break;
        }
    }
    if cur <= end {
        gaps.push((cur, end));
    }
    gaps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_25_tables_and_default_watchlist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("dahow.db");
        let storage = Storage::new(&db).expect("Storage::new");

        let wls = storage.list_watchlists().expect("list_watchlists");
        assert_eq!(wls.len(), 1);
        assert_eq!(wls[0].name, "核心觀察");
        assert_eq!(wls[0].item_count, 6);

        let items = storage
            .list_watchlist_items(wls[0].id)
            .expect("list_watchlist_items");
        let codes: Vec<&str> = items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, vec!["IX0001", "IX0043", "2330", "0050", "NDX", "AAPL"]);
    }

    #[test]
    fn chunks_date_ranges_at_360_days_and_respects_cache() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().join("dahow.db")).expect("Storage::new");

        let chunks = storage
            .missing_date_ranges("2023-01-01", "2024-12-31", true, false, 3)
            .expect("missing_date_ranges");
        assert_eq!(chunks.len(), 3);

        storage
            .record_sync_range("2023-01-01", "2023-12-31", 10, true)
            .expect("record_sync_range");
        let remaining = storage
            .missing_date_ranges("2023-01-01", "2024-06-30", true, false, 3)
            .expect("missing_date_ranges after record");
        assert_eq!(remaining, vec![("2024-01-01".to_string(), "2024-06-30".to_string())]);
    }

    #[test]
    fn chunk_date_range_keeps_three_year_sync_within_360_days() {
        let chunks = chunk_date_range("2023-12-26", "2026-12-25").expect("chunk_date_range");
        assert!(chunks.len() >= 3, "three-year window must split");
        assert_eq!(chunks.first().map(|c| c.0.as_str()), Some("2023-12-26"));
        assert_eq!(chunks.last().map(|c| c.1.as_str()), Some("2026-12-25"));
        for (begin, end) in &chunks {
            let start = NaiveDate::parse_from_str(begin, "%Y-%m-%d").expect("begin");
            let stop = NaiveDate::parse_from_str(end, "%Y-%m-%d").expect("end");
            let inclusive_days = (stop - start).num_days() + 1;
            assert!(
                inclusive_days <= MAX_CHUNK_DAYS,
                "{begin}..{end} is {inclusive_days} days"
            );
        }
    }

    #[test]
    fn chunk_date_range_splits_one_year_preset_of_365_days() {
        let chunks = chunk_date_range("2025-12-25", "2026-12-25").expect("chunk_date_range");
        assert_eq!(chunks.len(), 2);
        for (begin, end) in &chunks {
            let start = NaiveDate::parse_from_str(begin, "%Y-%m-%d").expect("begin");
            let stop = NaiveDate::parse_from_str(end, "%Y-%m-%d").expect("end");
            let inclusive_days = (stop - start).num_days() + 1;
            assert!(inclusive_days <= MAX_CHUNK_DAYS);
        }
    }
}
