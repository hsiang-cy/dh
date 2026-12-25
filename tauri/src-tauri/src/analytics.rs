//! Pure-Rust `DuckDB` 2.0.1 read-only analytics engine attaching local SQLite WAL.
//!
//! Exposes all 25 SQLite table views, 4 analytical views (`v_realized_trades`,
//! `v_positions_enriched`, `v_portfolio_risk_radar`, `v_daily_market_breadth`),
//! 10 strictly zero-win-rate SQL presets, and strict read-only SQL validation.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use duckdb::types::{TimeUnit, ValueRef};
use duckdb::{params_from_iter, Connection, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Number, Value};

#[derive(Debug)]
pub enum AnalyticsError {
    ReadOnlySql(String),
    DuckDb(duckdb::Error),
}

impl fmt::Display for AnalyticsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnlySql(msg) => write!(f, "{msg}"),
            Self::DuckDb(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for AnalyticsError {}

impl From<duckdb::Error> for AnalyticsError {
    fn from(value: duckdb::Error) -> Self {
        Self::DuckDb(value)
    }
}

pub const SQLITE_TABLES: &[&str] = &[
    "meta",
    "sync_ranges",
    "contracts",
    "profit_loss",
    "profit_loss_details",
    "positions",
    "position_details",
    "settlements",
    "account_snapshots",
    "contract_catalog",
    "watchlists",
    "watchlist_items",
    "trading_limits_snapshots",
    "profit_loss_summaries",
    "market_snapshots",
    "daily_quotes",
    "kbars",
    "regulatory_punish",
    "regulatory_notice",
    "credit_enquires",
    "short_stock_sources",
    "scanner_snapshots",
    "index_components_snapshot",
    "index_industry_groups",
    "stream_signals_log",
];

pub const ANALYTICS_VIEWS: &[&str] = &[
    "v_realized_trades",
    "v_positions_enriched",
    "v_portfolio_risk_radar",
    "v_daily_market_breadth",
];

/// 10 built-in `DuckDB` 2.0.1 read-only analytics SQL presets (strictly zero win-rate metrics).
pub const SQL_PRESETS: &[(&str, &str, &str)] = &[
    (
        "monthly_pnl",
        "月度已實現損益、報酬率與累計走勢",
        r"SELECT
    strftime(CAST(date AS DATE), '%Y-%m') AS 月份,
    COUNT(*) AS 筆數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(sell_amount), 0) AS 賣出金額,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 月報酬率百分比,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計,
    ROUND(SUM(SUM(pnl)) OVER (ORDER BY strftime(CAST(date AS DATE), '%Y-%m')), 0) AS 累計損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 1 DESC;",
    ),
    (
        "by_symbol",
        "各標的已實現損益、報酬率與持有天數排行",
        r"SELECT
    code AS 代碼,
    name AS 名稱,
    COUNT(*) AS 次數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 報酬率百分比,
    ROUND(AVG(holding_days), 1) AS 平均持有天數,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計
FROM v_realized_trades
GROUP BY code, name
ORDER BY 已實現損益 DESC;",
    ),
    (
        "holding_buckets",
        "持有天數區間損益與報酬分布",
        r"SELECT
    CASE
        WHEN holding_days IS NULL THEN '未載入明細'
        WHEN holding_days <= 7 THEN '0~7 天（短線）'
        WHEN holding_days <= 30 THEN '8~30 天（月內）'
        WHEN holding_days <= 90 THEN '31~90 天（季內）'
        WHEN holding_days <= 180 THEN '91~180 天（半年）'
        ELSE '180 天以上（長抱）'
    END AS 持有區間,
    COUNT(*) AS 筆數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 總損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 區間報酬率百分比,
    ROUND(AVG(pnl), 0) AS 平均單筆損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 總損益 DESC;",
    ),
    (
        "dca_vs_lot",
        "目前持股：零股／定期定額 vs 整張成本與含息報酬比較",
        r"SELECT
    pd.code AS 代碼,
    COALESCE(c.name, pd.code) AS 名稱,
    CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS 買入類型,
    COUNT(*) AS 買入次數,
    SUM(pd.quantity) AS 總股數,
    ROUND(SUM(pd.cost), 0) AS 總成本,
    ROUND(SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0), 2) AS 平均成本,
    ROUND(SUM(pd.pnl), 0) AS 未實現損益,
    ROUND(SUM(pd.ex_dividends), 0) AS 累計除息,
    ROUND(SUM(pd.pnl + pd.ex_dividends), 0) AS 含息損益,
    ROUND(100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0), 2) AS 含息報酬率百分比
FROM position_details pd
LEFT JOIN contracts c ON c.code = pd.code
GROUP BY 1, 2, 3
ORDER BY pd.code, 買入類型;",
    ),
    (
        "buy_calendar",
        "目前持股：各月投入資金分布",
        r"SELECT
    strftime(CAST(buy_date AS DATE), '%Y-%m') AS 買入月份,
    COUNT(*) AS 買入筆數,
    COUNT(DISTINCT code) AS 標的數,
    ROUND(SUM(cost), 0) AS 投入金額,
    ROUND(SUM(fee), 0) AS 手續費,
    ROUND(SUM(pnl), 0) AS 該批未實現損益
FROM position_details
GROUP BY 1
ORDER BY 1 DESC;",
    ),
    (
        "portfolio_risk_radar",
        "持股與自選股監理／籌碼風險雷達",
        r"SELECT
    code AS 代碼,
    name AS 名稱,
    sources AS 追蹤來源,
    punish_status AS 處置狀態,
    punish_end_date AS 處置迄日,
    notice_status AS 注意狀態,
    margin_unit AS 融資剩餘張,
    short_unit AS 融券剩餘張,
    short_stock_source AS 或有券源
FROM v_portfolio_risk_radar
ORDER BY risk_priority ASC, code ASC;",
    ),
    (
        "industry_structure",
        "加權指數 32 產業點數貢獻與強弱廣度",
        r"SELECT
    category AS 產業代碼,
    name AS 產業名稱,
    item_count AS 家數,
    ROUND(weighted_pct_chg, 2) AS 加權漲跌幅百分比,
    ROUND(equal_weight_pct_chg, 2) AS 等權漲跌幅百分比,
    ROUND(points, 2) AS 貢獻點數,
    ROUND(reference_weight_ppm / 10000.0, 2) AS 權重百分比,
    ROUND(amount_share_bps / 100.0, 2) AS 成交占比百分比,
    advance_count AS 上漲,
    decline_count AS 下跌,
    ROUND(breadth_bps / 100.0, 1) AS 廣度百分比
FROM index_industry_groups
WHERE index_code = 'IX0001'
ORDER BY points DESC;",
    ),
    (
        "kbar_15m_vwap",
        "1 分 K 棒即時重採樣（15 分 K + VWAP，DuckDB time_bucket）",
        r"SELECT
    code AS 代碼,
    strftime(
        time_bucket(INTERVAL '15 minutes', TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))),
        '%Y-%m-%d %H:%M'
    ) AS 時間區間,
    arg_min(open, ts) AS 開盤,
    MAX(high) AS 最高,
    MIN(low) AS 最低,
    arg_max(close, ts) AS 收盤,
    SUM(volume) AS 成交量,
    ROUND(SUM(amount) / NULLIF(SUM(volume) * 1000.0, 0), 2) AS 區間均價估算
FROM kbars
WHERE region = 'TW'
GROUP BY 1, 2
ORDER BY 1, 2 DESC
LIMIT 200;",
    ),
    (
        "market_top_turnover",
        "全市場日行情高成交額與振幅篩選（daily_quotes）",
        r"WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)
SELECT
    dq.trade_date AS 日期,
    dq.code AS 代碼,
    COALESCE(c.name, dq.code) AS 名稱,
    dq.open AS 開盤,
    dq.high AS 最高,
    dq.low AS 最低,
    dq.close AS 收盤,
    ROUND(100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0), 2) AS 日內振幅百分比,
    dq.volume AS 成交量張,
    ROUND(dq.amount / 1e8, 2) AS 成交額億
FROM daily_quotes dq
JOIN latest l ON l.d = dq.trade_date
LEFT JOIN contracts c ON c.code = dq.code
ORDER BY dq.amount DESC
LIMIT 50;",
    ),
    (
        "net_worth_history",
        "資產淨值與現金／持股配置走勢",
        r"SELECT
    snapshot_date AS 日期,
    ROUND(COALESCE(acc_balance, 0), 0) AS 銀行餘額,
    ROUND(COALESCE(total_cost, 0), 0) AS 持股成本,
    ROUND(COALESCE(total_market_value, 0), 0) AS 持股市值,
    ROUND(COALESCE(total_unrealized_pnl, 0), 0) AS 未實現損益,
    ROUND(COALESCE(total_ex_dividends, 0), 0) AS 累計除息,
    ROUND(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0) AS 總資產估算,
    ROUND(
        100.0 * COALESCE(total_market_value, 0)
        / NULLIF(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0),
        1
    ) AS 持股水位百分比
FROM account_snapshots
ORDER BY snapshot_date DESC;",
    ),
];

const ALLOWED_READ_PREFIXES: &[&str] = &[
    "SELECT",
    "WITH",
    "SHOW",
    "DESCRIBE",
    "DESC",
    "EXPLAIN",
    "SUMMARIZE",
    "VALUES",
    "FROM",
    "TABLE",
];

const FORBIDDEN_SQL_KEYWORDS: &[&str] = &[
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "DROP",
    "ALTER",
    "CREATE",
    "ATTACH",
    "DETACH",
    "COPY",
    "PRAGMA",
    "CALL",
    "INSTALL",
    "LOAD",
    "EXPORT",
    "IMPORT",
    "SET",
    "RESET",
    "CHECKPOINT",
    "VACUUM",
    "TRUNCATE",
];

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RealizedQuery {
    pub start_date: String,
    pub end_date: String,
    pub keyword: String,
    pub pnl_filter: String,
    pub sort_by: String,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KBarQuery {
    pub code: String,
    pub region: String,
    pub start: String,
    pub end: String,
    pub interval: String,
    pub limit: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DailyQuotesQuery {
    pub date: String,
    pub keyword: String,
    pub min_amount: f64,
    pub min_amplitude: f64,
    pub sort_by: String,
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OverviewKpis {
    pub trade_count: i64,
    pub symbol_count: i64,
    pub total_pnl: f64,
    pub total_cost: f64,
    pub total_sell_amount: f64,
    pub total_return_pct: f64,
    pub win_count: i64,
    pub loss_count: i64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub profit_factor: Option<f64>,
    pub avg_win: f64,
    pub avg_loss: f64,
    pub total_fee: f64,
    pub total_tax: f64,
    pub avg_holding_days: Option<f64>,
    pub pos_count: i64,
    pub pos_cost: f64,
    pub pos_mv: f64,
    pub pos_pnl: f64,
    pub pos_ex_div: f64,
    pub pos_fee: f64,
    pub acc_balance: Option<f64>,
    pub last_balance_date: String,
}

/// Validates that user-supplied SQL is strictly read-only and single-statement.
pub fn validate_readonly_sql(sql: &str) -> Result<String, AnalyticsError> {
    let cleaned = sql.trim();
    if cleaned.is_empty() {
        return Err(AnalyticsError::ReadOnlySql("請輸入 SQL 查詢語句".to_string()));
    }

    let sanitized = strip_comments_and_string_literals(cleaned);
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        return Err(AnalyticsError::ReadOnlySql("請輸入 SQL 查詢語句".to_string()));
    }

    // Reject multiple statements (allow a single trailing semicolon).
    let without_trailing_semi = trimmed.trim_end_matches(';');
    if without_trailing_semi.contains(';') {
        return Err(AnalyticsError::ReadOnlySql(
            "僅允許唯讀查詢（禁止 ;）".to_string(),
        ));
    }

    let tokens = extract_ascii_ident_tokens(without_trailing_semi);
    let Some(first) = tokens.first() else {
        return Err(AnalyticsError::ReadOnlySql("請輸入 SQL 查詢語句".to_string()));
    };

    if !ALLOWED_READ_PREFIXES.contains(&first.as_str()) {
        return Err(AnalyticsError::ReadOnlySql(format!(
            "僅允許唯讀查詢（禁止 {first}）"
        )));
    }

    for tok in &tokens {
        if FORBIDDEN_SQL_KEYWORDS.contains(&tok.as_str()) {
            return Err(AnalyticsError::ReadOnlySql(format!(
                "僅允許唯讀查詢（禁止 {tok}）"
            )));
        }
    }

    Ok(cleaned.to_string())
}

fn strip_comments_and_string_literals(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Line comment `-- ...`
        if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // Block comment `/* ... */`
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            out.push(' ');
            continue;
        }
        // Single-quoted string literal `'...'` with `''` escape
        if bytes[i] == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str("''");
            continue;
        }
        // Safe to advance by UTF-8 char boundary
        let ch = input[i..].chars().next().expect("valid char");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn extract_ascii_ident_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphabetic() || ch == '_' {
            cur.push(ch.to_ascii_uppercase());
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Returns the cached `DuckDB` engine version string (e.g. `v2.0.1`).
pub fn duckdb_version() -> String {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            Connection::open_in_memory()
                .ok()
                .and_then(|con| {
                    con.query_row("SELECT version()", [], |r| r.get::<_, String>(0))
                        .ok()
                })
                .unwrap_or_else(|| "2.0.1".to_string())
        })
        .clone()
}

/// Pure-Rust `DuckDB` 2.0.1 analytics engine attaching the local SQLite database read-only.
#[derive(Clone)]
pub struct AnalyticsEngine {
    db_path: PathBuf,
}

impl AnalyticsEngine {
    pub fn new(db_path: impl AsRef<Path>) -> Self {
        Self {
            db_path: db_path.as_ref().to_path_buf(),
        }
    }

    fn connect(&self) -> Result<Connection, AnalyticsError> {
        let con = Connection::open_in_memory()?;
        let path_str = self.db_path.to_string_lossy().replace('\'', "''");
        con.execute_batch(&format!(
            "ATTACH '{path_str}' AS sdb (TYPE sqlite, READ_ONLY);"
        ))?;

        let mut view_sql = String::with_capacity(2048);
        for tbl in SQLITE_TABLES {
            view_sql.push_str("CREATE TEMP VIEW ");
            view_sql.push_str(tbl);
            view_sql.push_str(" AS SELECT * FROM sdb.");
            view_sql.push_str(tbl);
            view_sql.push_str(";\n");
        }
        con.execute_batch(&view_sql)?;
        Self::create_analysis_views(&con)?;
        Ok(con)
    }

    #[allow(clippy::too_many_lines)]
    fn create_analysis_views(con: &Connection) -> Result<(), AnalyticsError> {
        con.execute_batch(
            r"
            CREATE TEMP VIEW v_realized_trades AS
            WITH d_agg AS (
                SELECT
                    pl_id,
                    COUNT(*) AS buy_lot_count,
                    MIN(buy_date) AS first_buy_date,
                    MAX(buy_date) AS last_buy_date,
                    SUM(cost) AS detail_cost,
                    SUM(fee) AS total_fee,
                    SUM(tax) AS total_tax,
                    SUM(ex_dividend_amt) AS ex_dividend_amt,
                    SUM(interest) AS total_interest,
                    SUM(buy_price * quantity) / NULLIF(SUM(quantity), 0) AS avg_buy_price
                FROM profit_loss_details
                GROUP BY pl_id
            ),
            base AS (
                SELECT
                    pl.id,
                    pl.date,
                    pl.code,
                    COALESCE(c.name, pl.code) AS name,
                    COALESCE(c.exchange, '') AS exchange,
                    pl.quantity,
                    pl.price AS sell_price,
                    pl.quantity * pl.price AS sell_amount,
                    pl.pnl,
                    pl.pr_ratio,
                    pl.cond,
                    pl.dseq,
                    pl.seqno,
                    pl.details_fetched,
                    COALESCE(d.buy_lot_count, 0) AS buy_lot_count,
                    d.first_buy_date,
                    d.avg_buy_price,
                    COALESCE(d.detail_cost, (pl.quantity * pl.price) - pl.pnl) AS buy_cost,
                    COALESCE(d.total_fee, 0.0) AS total_fee,
                    COALESCE(d.total_tax, 0.0) AS total_tax,
                    COALESCE(d.ex_dividend_amt, 0.0) AS ex_dividend_amt,
                    CASE
                        WHEN d.first_buy_date IS NOT NULL AND length(d.first_buy_date) = 10 AND length(pl.date) = 10
                        THEN DATEDIFF('day', CAST(d.first_buy_date AS DATE), CAST(pl.date AS DATE))
                        ELSE NULL
                    END AS holding_days
                FROM profit_loss pl
                LEFT JOIN contracts c ON c.code = pl.code
                LEFT JOIN d_agg d ON d.pl_id = pl.id
            )
            SELECT
                *,
                COALESCE(100.0 * pnl / NULLIF(buy_cost, 0), pr_ratio * 100.0) AS return_pct
            FROM base;

            CREATE TEMP VIEW v_positions_enriched AS
            WITH pd_agg AS (
                SELECT
                    code,
                    COUNT(*) AS lot_count,
                    MIN(buy_date) AS first_buy_date,
                    SUM(cost) AS total_cost,
                    SUM(market_value) AS market_value,
                    SUM(fee) AS total_fee,
                    SUM(ex_dividends) AS total_ex_dividends
                FROM position_details
                GROUP BY code
            ),
            active_punish AS (
                SELECT code, MAX(interval) AS punish_interval, MAX(end_date) AS punish_end_date
                FROM regulatory_punish
                WHERE end_date >= strftime(current_date, '%Y-%m-%d')
                GROUP BY code
            ),
            latest_notice AS (
                SELECT code, MAX(announced_date) AS notice_date
                FROM regulatory_notice
                GROUP BY code
            ),
            idx_weight AS (
                SELECT code, MAX(reference_weight_ppm) AS index_weight_ppm
                FROM index_components_snapshot
                WHERE index_code = 'IX0001'
                GROUP BY code
            )
            SELECT
                p.code,
                COALESCE(cc.name, c.name, p.code) AS name,
                COALESCE(cc.exchange, c.exchange, '') AS exchange,
                COALESCE(cc.category, c.category, '') AS category,
                COALESCE(cc.day_trade, '') AS day_trade,
                p.cond,
                p.direction,
                p.quantity,
                p.avg_price,
                p.last_price,
                p.pnl,
                p.yd_quantity,
                COALESCE(a.lot_count, 0) AS lot_count,
                a.first_buy_date,
                COALESCE(a.total_cost, p.quantity * p.avg_price) AS total_cost,
                COALESCE(a.market_value, p.quantity * p.last_price) AS market_value,
                COALESCE(a.total_fee, 0.0) AS total_fee,
                COALESCE(a.total_ex_dividends, 0.0) AS total_ex_dividends,
                p.pnl + COALESCE(a.total_ex_dividends, 0.0) AS total_return_with_div,
                100.0 * p.pnl / NULLIF(COALESCE(a.total_cost, p.quantity * p.avg_price), 0) AS pnl_pct,
                100.0 * (p.pnl + COALESCE(a.total_ex_dividends, 0.0))
                    / NULLIF(COALESCE(a.total_cost, p.quantity * p.avg_price), 0) AS return_with_div_pct,
                ms.close AS snapshot_close,
                ms.change_rate AS snapshot_change_rate,
                ce.margin_unit,
                ce.short_unit,
                ss.short_stock_source,
                iw.index_weight_ppm,
                CASE WHEN ap.code IS NOT NULL THEN TRUE ELSE FALSE END AS is_punish,
                COALESCE(ap.punish_interval, '') AS punish_interval,
                COALESCE(ap.punish_end_date, '') AS punish_end_date,
                CASE WHEN ln.code IS NOT NULL THEN TRUE ELSE FALSE END AS is_notice,
                COALESCE(ln.notice_date, '') AS notice_date
            FROM positions p
            LEFT JOIN contracts c ON c.code = p.code
            LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = p.code
            LEFT JOIN pd_agg a ON a.code = p.code
            LEFT JOIN market_snapshots ms ON ms.region = 'TW' AND ms.security_type = 'STK' AND ms.code = p.code
            LEFT JOIN credit_enquires ce ON ce.code = p.code
            LEFT JOIN short_stock_sources ss ON ss.code = p.code
            LEFT JOIN idx_weight iw ON iw.code = p.code
            LEFT JOIN active_punish ap ON ap.code = p.code
            LEFT JOIN latest_notice ln ON ln.code = p.code;

            CREATE TEMP VIEW v_portfolio_risk_radar AS
            WITH tracked AS (
                SELECT code, '持股' AS source FROM positions
                UNION
                SELECT code, '自選' AS source
                FROM watchlist_items
                WHERE region = 'TW' AND security_type = 'STK'
            ),
            grouped_sources AS (
                SELECT code, STRING_AGG(DISTINCT source, '+') AS sources
                FROM tracked
                GROUP BY code
            ),
            active_punish AS (
                SELECT code, MAX(interval) AS interval, MAX(end_date) AS end_date
                FROM regulatory_punish
                WHERE end_date >= strftime(current_date, '%Y-%m-%d')
                GROUP BY code
            ),
            latest_notice AS (
                SELECT code, MAX(announced_date) AS announced_date
                FROM regulatory_notice
                GROUP BY code
            )
            SELECT
                gs.code,
                COALESCE(cc.name, c.name, gs.code) AS name,
                gs.sources,
                CASE WHEN p.code IS NOT NULL THEN '處置(' || p.interval || ')' ELSE '' END AS punish_status,
                COALESCE(p.end_date, '') AS punish_end_date,
                CASE WHEN n.code IS NOT NULL THEN '注意(' || n.announced_date || ')' ELSE '' END AS notice_status,
                COALESCE(cc.trading_suspended, 0) AS trading_suspended,
                ce.margin_unit,
                ce.short_unit,
                ce.margin_loan_ratio,
                ce.short_margin_ratio,
                ss.short_stock_source,
                CASE
                    WHEN p.code IS NOT NULL THEN 0
                    WHEN COALESCE(cc.trading_suspended, 0) = 1 THEN 1
                    WHEN n.code IS NOT NULL THEN 2
                    ELSE 3
                END AS risk_priority
            FROM grouped_sources gs
            LEFT JOIN contracts c ON c.code = gs.code
            LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = gs.code
            LEFT JOIN active_punish p ON p.code = gs.code
            LEFT JOIN latest_notice n ON n.code = gs.code
            LEFT JOIN credit_enquires ce ON ce.code = gs.code
            LEFT JOIN short_stock_sources ss ON ss.code = gs.code;

            CREATE TEMP VIEW v_daily_market_breadth AS
            SELECT
                trade_date,
                COUNT(*) AS stock_count,
                SUM(amount) AS total_amount,
                SUM(volume) AS total_volume,
                COUNT(*) FILTER (WHERE close > open) AS up_count,
                COUNT(*) FILTER (WHERE close < open) AS down_count,
                COUNT(*) FILTER (WHERE close = open) AS flat_count,
                ROUND(AVG(100.0 * (high - low) / NULLIF(open, 0)), 2) AS avg_amplitude_pct
            FROM daily_quotes
            GROUP BY trade_date
            ORDER BY trade_date DESC;
            ",
        )?;
        Ok(())
    }

    fn build_realized_where(
        start_date: &str,
        end_date: &str,
        keyword: &str,
        pnl_filter: &str,
    ) -> (String, Vec<duckdb::types::Value>) {
        let mut clauses: Vec<&'static str> = Vec::new();
        let mut params: Vec<duckdb::types::Value> = Vec::new();
        if !start_date.trim().is_empty() {
            clauses.push("date >= ?");
            params.push(duckdb::types::Value::Text(start_date.trim().to_string()));
        }
        if !end_date.trim().is_empty() {
            clauses.push("date <= ?");
            params.push(duckdb::types::Value::Text(end_date.trim().to_string()));
        }
        let kw = keyword.trim();
        if !kw.is_empty() {
            clauses.push("(LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?))");
            let like = format!("%{kw}%");
            params.push(duckdb::types::Value::Text(like.clone()));
            params.push(duckdb::types::Value::Text(like));
        }
        if pnl_filter == "win" {
            clauses.push("pnl > 0");
        } else if pnl_filter == "loss" {
            clauses.push("pnl < 0");
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        (where_sql, params)
    }

    // ---------------- Tab 1: Overview & Account ----------------
    #[allow(clippy::too_many_lines)]
    pub fn get_overview_kpis(
        &self,
        start_date: &str,
        end_date: &str,
        keyword: &str,
        pnl_filter: &str,
    ) -> Result<OverviewKpis, AnalyticsError> {
        let (where_sql, params) =
            Self::build_realized_where(start_date, end_date, keyword, pnl_filter);
        let con = self.connect()?;

        let r_sql = format!(
            "SELECT
                COUNT(*) AS trade_count,
                COUNT(DISTINCT code) AS symbol_count,
                COALESCE(SUM(pnl), 0.0) AS total_pnl,
                COALESCE(SUM(buy_cost), 0.0) AS total_cost,
                COALESCE(SUM(sell_amount), 0.0) AS total_sell_amount,
                COUNT(*) FILTER (WHERE pnl > 0) AS win_count,
                COUNT(*) FILTER (WHERE pnl < 0) AS loss_count,
                COALESCE(SUM(pnl) FILTER (WHERE pnl > 0), 0.0) AS gross_profit,
                COALESCE(ABS(SUM(pnl) FILTER (WHERE pnl < 0)), 0.0) AS gross_loss,
                AVG(pnl) FILTER (WHERE pnl > 0) AS avg_win,
                AVG(pnl) FILTER (WHERE pnl < 0) AS avg_loss,
                COALESCE(SUM(total_fee), 0.0) AS total_fee,
                COALESCE(SUM(total_tax), 0.0) AS total_tax,
                AVG(holding_days) AS avg_holding_days
            FROM v_realized_trades
            {where_sql}"
        );
        let mut r_stmt = con.prepare(&r_sql)?;
        let r_vals = r_stmt.query_row(params_from_iter(params.iter()), |row| {
            Ok((
                row.get::<_, i64>(0).unwrap_or(0),
                row.get::<_, i64>(1).unwrap_or(0),
                row.get::<_, f64>(2).unwrap_or(0.0),
                row.get::<_, f64>(3).unwrap_or(0.0),
                row.get::<_, f64>(4).unwrap_or(0.0),
                row.get::<_, i64>(5).unwrap_or(0),
                row.get::<_, i64>(6).unwrap_or(0),
                row.get::<_, f64>(7).unwrap_or(0.0),
                row.get::<_, f64>(8).unwrap_or(0.0),
                row.get::<_, Option<f64>>(9).unwrap_or(None),
                row.get::<_, Option<f64>>(10).unwrap_or(None),
                row.get::<_, f64>(11).unwrap_or(0.0),
                row.get::<_, f64>(12).unwrap_or(0.0),
                row.get::<_, Option<f64>>(13).unwrap_or(None),
            ))
        })?;

        let p_vals = con.query_row(
            "WITH pd AS (
                SELECT
                    COALESCE(SUM(cost), 0.0) AS pos_cost,
                    COALESCE(SUM(market_value), 0.0) AS pos_mv,
                    COALESCE(SUM(ex_dividends), 0.0) AS pos_ex_div,
                    COALESCE(SUM(fee), 0.0) AS pos_fee
                FROM position_details
            ),
            ps AS (
                SELECT
                    COUNT(*) AS pos_count,
                    COALESCE(SUM(pnl), 0.0) AS pos_pnl
                FROM positions
            )
            SELECT ps.pos_count, pd.pos_cost, pd.pos_mv, ps.pos_pnl, pd.pos_ex_div, pd.pos_fee
            FROM ps, pd",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0).unwrap_or(0),
                    row.get::<_, f64>(1).unwrap_or(0.0),
                    row.get::<_, f64>(2).unwrap_or(0.0),
                    row.get::<_, f64>(3).unwrap_or(0.0),
                    row.get::<_, f64>(4).unwrap_or(0.0),
                    row.get::<_, f64>(5).unwrap_or(0.0),
                ))
            },
        )?;

        let bal_row: Option<(f64, String)> = con
            .query_row(
                "SELECT acc_balance, snapshot_date
                 FROM account_snapshots
                 WHERE acc_balance IS NOT NULL
                 ORDER BY snapshot_date DESC
                 LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();

        let mut meta_map: HashMap<String, String> = HashMap::new();
        {
            let mut m_stmt =
                con.prepare("SELECT key, value FROM meta WHERE key IN ('last_balance', 'last_balance_date')")?;
            let m_rows = m_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for pair in m_rows.flatten() {
                meta_map.insert(pair.0, pair.1);
            }
        }

        let mut last_balance_date = meta_map.get("last_balance_date").cloned().unwrap_or_default();
        let acc_balance = if let Some((bal, snap_date)) = bal_row {
            if last_balance_date.is_empty() {
                last_balance_date = snap_date;
            }
            Some(bal)
        } else {
            meta_map
                .get("last_balance")
                .and_then(|s| s.trim().parse::<f64>().ok())
        };

        let total_pnl = r_vals.2;
        let total_cost = r_vals.3;
        let gross_profit = r_vals.7;
        let gross_loss = r_vals.8;

        Ok(OverviewKpis {
            trade_count: r_vals.0,
            symbol_count: r_vals.1,
            total_pnl,
            total_cost,
            total_sell_amount: r_vals.4,
            total_return_pct: if total_cost.abs() > f64::EPSILON {
                100.0 * total_pnl / total_cost
            } else {
                0.0
            },
            win_count: r_vals.5,
            loss_count: r_vals.6,
            gross_profit,
            gross_loss,
            profit_factor: if gross_loss > 0.0 {
                Some(gross_profit / gross_loss)
            } else {
                None
            },
            avg_win: r_vals.9.unwrap_or(0.0),
            avg_loss: r_vals.10.unwrap_or(0.0),
            total_fee: r_vals.11,
            total_tax: r_vals.12,
            avg_holding_days: r_vals.13,
            pos_count: p_vals.0,
            pos_cost: p_vals.1,
            pos_mv: p_vals.2,
            pos_pnl: p_vals.3,
            pos_ex_div: p_vals.4,
            pos_fee: p_vals.5,
            acc_balance,
            last_balance_date,
        })
    }

    pub fn get_monthly_pnl(
        &self,
        start_date: &str,
        end_date: &str,
        keyword: &str,
        pnl_filter: &str,
    ) -> Result<Vec<Value>, AnalyticsError> {
        let (where_sql, params) =
            Self::build_realized_where(start_date, end_date, keyword, pnl_filter);
        let con = self.connect()?;
        let sql = format!(
            "WITH m AS (
                SELECT
                    strftime(CAST(date AS DATE), '%Y-%m') AS month,
                    COUNT(*) AS trades,
                    SUM(quantity) AS shares,
                    SUM(buy_cost) AS buy_cost,
                    SUM(sell_amount) AS sell_amount,
                    SUM(pnl) AS pnl,
                    SUM(total_fee + total_tax) AS fees_and_tax
                FROM v_realized_trades
                {where_sql}
                GROUP BY 1
            )
            SELECT
                month,
                trades,
                shares,
                buy_cost,
                sell_amount,
                pnl,
                100.0 * pnl / NULLIF(buy_cost, 0) AS return_pct,
                SUM(pnl) OVER (ORDER BY month) AS cum_pnl,
                fees_and_tax
            FROM m
            ORDER BY month DESC"
        );
        query_to_json_objects(&con, &sql, &params)
    }

    pub fn get_symbol_ranking(
        &self,
        start_date: &str,
        end_date: &str,
        keyword: &str,
        pnl_filter: &str,
    ) -> Result<Vec<Value>, AnalyticsError> {
        let (where_sql, params) =
            Self::build_realized_where(start_date, end_date, keyword, pnl_filter);
        let con = self.connect()?;
        let sql = format!(
            "SELECT
                code,
                name,
                COUNT(*) AS trades,
                SUM(quantity) AS shares,
                SUM(buy_cost) AS buy_cost,
                SUM(sell_amount) AS sell_amount,
                SUM(pnl) AS pnl,
                100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0) AS return_pct,
                AVG(holding_days) AS avg_holding_days,
                SUM(total_fee + total_tax) AS fees_and_tax
            FROM v_realized_trades
            {where_sql}
            GROUP BY code, name
            ORDER BY pnl DESC"
        );
        query_to_json_objects(&con, &sql, &params)
    }

    pub fn get_net_worth_history(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT
                snapshot_date,
                acc_balance,
                total_cost,
                total_market_value,
                total_unrealized_pnl,
                total_ex_dividends,
                COALESCE(acc_balance, 0.0) + COALESCE(total_market_value, 0.0) AS total_assets,
                100.0 * COALESCE(total_market_value, 0.0)
                    / NULLIF(COALESCE(acc_balance, 0.0) + COALESCE(total_market_value, 0.0), 0.0)
                    AS equity_ratio_pct
            FROM account_snapshots
            ORDER BY snapshot_date ASC",
            &[],
        )
    }

    pub fn get_settlements(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT t_day, date, amount, updated_at FROM settlements ORDER BY t_day ASC",
            &[],
        )
    }

    pub fn get_account_balance(&self) -> Result<Value, AnalyticsError> {
        let con = self.connect()?;
        let snap: Option<(f64, String, String)> = con
            .query_row(
                "SELECT acc_balance, snapshot_date, updated_at
                 FROM account_snapshots
                 WHERE acc_balance IS NOT NULL
                 ORDER BY snapshot_date DESC
                 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();

        let mut meta: HashMap<String, String> = HashMap::new();
        {
            let mut stmt =
                con.prepare("SELECT key, value FROM meta WHERE key IN ('last_balance', 'last_balance_date')")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for pair in rows.flatten() {
                meta.insert(pair.0, pair.1);
            }
        }

        if let Some((bal, snap_date, updated_at)) = snap {
            let date = meta
                .get("last_balance_date")
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or(snap_date);
            return Ok(json!({
                "acc_balance": bal,
                "date": date,
                "updated_at": updated_at,
            }));
        }

        let bal_val = meta
            .get("last_balance")
            .and_then(|s| s.trim().parse::<f64>().ok());
        Ok(json!({
            "acc_balance": bal_val,
            "date": meta.get("last_balance_date").cloned().unwrap_or_default(),
            "updated_at": "",
        }))
    }

    // ---------------- Tab 2: Positions & Tab 3: Realized ----------------
    pub fn get_positions_with_details(
        &self,
        keyword: &str,
    ) -> Result<(Vec<Value>, Vec<Value>), AnalyticsError> {
        let kw = keyword.trim();
        let (where_sql, params) = if kw.is_empty() {
            (String::new(), Vec::new())
        } else {
            let like = format!("%{kw}%");
            (
                "WHERE LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?)".to_string(),
                vec![
                    duckdb::types::Value::Text(like.clone()),
                    duckdb::types::Value::Text(like),
                ],
            )
        };

        let con = self.connect()?;
        let pos_sql = format!(
            "SELECT * FROM v_positions_enriched {where_sql} ORDER BY market_value DESC"
        );
        let mut positions = query_to_json_objects(&con, &pos_sql, &params)?;

        let details = query_to_json_objects(
            &con,
            "SELECT code, buy_date, quantity, cost, market_value, pnl,
                    fee, ex_dividends, interest, dseq, cond, direction
             FROM position_details
             ORDER BY code ASC, buy_date DESC, id DESC",
            &[],
        )?;
        let settlements = query_to_json_objects(
            &con,
            "SELECT t_day, date, amount, updated_at FROM settlements ORDER BY t_day ASC",
            &[],
        )?;

        let mut by_code: HashMap<String, Vec<Value>> = HashMap::new();
        for d in details {
            if let Some(code) = d.get("code").and_then(Value::as_str) {
                by_code.entry(code.to_string()).or_default().push(d);
            }
        }
        for p in &mut positions {
            if let Some(obj) = p.as_object_mut() {
                let code = obj
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let lots = by_code.remove(&code).unwrap_or_default();
                obj.insert("lots".to_string(), Value::Array(lots));
            }
        }

        Ok((positions, settlements))
    }

    pub fn get_positions_dca_vs_lot(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT
                pd.code,
                COALESCE(c.name, pd.code) AS name,
                CASE WHEN pd.quantity < 1000 THEN 'odd_lot' ELSE 'round_lot' END AS lot_type,
                CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS lot_type_label,
                COUNT(*) AS buy_count,
                SUM(pd.quantity) AS total_shares,
                SUM(pd.cost) AS total_cost,
                SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0) AS avg_cost,
                SUM(pd.market_value) AS market_value,
                SUM(pd.pnl) AS unrealized_pnl,
                SUM(pd.ex_dividends) AS total_ex_dividends,
                SUM(pd.pnl + pd.ex_dividends) AS total_return_with_div,
                100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0) AS return_with_div_pct
            FROM position_details pd
            LEFT JOIN contracts c ON c.code = pd.code
            GROUP BY 1, 2, 3, 4
            ORDER BY pd.code ASC, lot_type ASC",
            &[],
        )
    }

    pub fn get_realized_trades(&self, query: &RealizedQuery) -> Result<Value, AnalyticsError> {
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 5000);
        let (where_sql, params) = Self::build_realized_where(
            &query.start_date,
            &query.end_date,
            &query.keyword,
            &query.pnl_filter,
        );
        let order_sql = match query.sort_by.as_str() {
            "date_asc" => "date ASC, id ASC",
            "pnl_desc" => "pnl DESC, date DESC",
            "pnl_asc" => "pnl ASC, date DESC",
            "ratio_desc" | "return_desc" => "return_pct DESC, date DESC",
            "ratio_asc" | "return_asc" => "return_pct ASC, date DESC",
            _ => "date DESC, id DESC",
        };
        let offset = (page - 1) * page_size;

        let con = self.connect()?;
        let cnt_sql = format!("SELECT COUNT(*) FROM v_realized_trades {where_sql}");
        let mut cnt_stmt = con.prepare(&cnt_sql)?;
        let total: i64 = cnt_stmt.query_row(params_from_iter(params.iter()), |r| r.get(0))?;

        let mut list_params = params;
        list_params.push(duckdb::types::Value::BigInt(page_size));
        list_params.push(duckdb::types::Value::BigInt(offset));
        let list_sql = format!(
            "SELECT * FROM v_realized_trades {where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?"
        );
        let items = query_to_json_objects(&con, &list_sql, &list_params)?;

        Ok(json!({
            "total": total,
            "page": page,
            "page_size": page_size,
            "items": items,
        }))
    }

    pub fn get_realized_trade_details(&self, pl_id: i64) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT pl_id, buy_date, code, quantity, buy_price, cost, fee, tax,
                    ex_dividend_amt, interest, dseq, trade_type, cond
             FROM profit_loss_details
             WHERE pl_id = ?
             ORDER BY buy_date ASC, id ASC",
            &[duckdb::types::Value::BigInt(pl_id)],
        )
    }

    /// All buy/sell records for one exact symbol: still-held lots plus closed trades.
    #[allow(clippy::too_many_lines)]
    pub fn get_symbol_trades(&self, code: &str) -> Result<Value, AnalyticsError> {
        let code = code.trim();
        if code.is_empty() {
            return Ok(json!({
                "code": "",
                "name": "",
                "holding": Value::Null,
                "trades": [],
            }));
        }
        let code_param = duckdb::types::Value::Text(code.to_string());
        let con = self.connect()?;
        let names = query_to_json_objects(
            &con,
            "SELECT COALESCE(name, ?) AS name FROM contracts WHERE LOWER(code) = LOWER(?) LIMIT 1",
            &[code_param.clone(), code_param.clone()],
        )?;
        let name = names
            .first()
            .and_then(|row| row.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(code)
            .to_string();
        let holdings = query_to_json_objects(
            &con,
            "SELECT * FROM v_positions_enriched WHERE LOWER(code) = LOWER(?) LIMIT 1",
            std::slice::from_ref(&code_param),
        )?;
        let open_buys = query_to_json_objects(
            &con,
            "SELECT buy_date AS date, 'buy' AS side, 'held_lot' AS kind, code, quantity,
                    CASE WHEN quantity = 0 THEN 0.0 ELSE cost / quantity END AS price,
                    cost AS amount, fee, 0.0 AS tax, pnl, ex_dividends, dseq, cond
             FROM position_details
             WHERE LOWER(code) = LOWER(?)
             ORDER BY buy_date ASC, id ASC",
            std::slice::from_ref(&code_param),
        )?;
        let sells = query_to_json_objects(
            &con,
            "SELECT date, 'sell' AS side, 'realized' AS kind, id AS pl_id, code, quantity,
                    sell_price AS price, sell_amount AS amount, total_fee AS fee, total_tax AS tax,
                    pnl, ex_dividend_amt AS ex_dividends, dseq, cond
             FROM v_realized_trades
             WHERE LOWER(code) = LOWER(?)
             ORDER BY date ASC, id ASC",
            std::slice::from_ref(&code_param),
        )?;
        let closed_buys = query_to_json_objects(
            &con,
            "SELECT d.buy_date AS date, 'buy' AS side, 'closed_buy' AS kind, d.pl_id, d.code,
                    d.quantity, d.buy_price AS price, d.cost AS amount, d.fee, d.tax,
                    NULL AS pnl, d.ex_dividend_amt AS ex_dividends, d.dseq, d.cond,
                    pl.date AS sell_date
             FROM profit_loss_details d
             JOIN profit_loss pl ON pl.id = d.pl_id
             WHERE LOWER(d.code) = LOWER(?)
             ORDER BY d.buy_date ASC, d.id ASC",
            &[code_param],
        )?;
        let mut trades = Vec::new();
        trades.extend(open_buys);
        trades.extend(closed_buys);
        trades.extend(sells);
        trades.sort_by(|a, b| {
            let da = a.get("date").and_then(Value::as_str).unwrap_or("");
            let db = b.get("date").and_then(Value::as_str).unwrap_or("");
            da.cmp(db).then_with(|| {
                let sa = a.get("side").and_then(Value::as_str).unwrap_or("");
                let sb = b.get("side").and_then(Value::as_str).unwrap_or("");
                sa.cmp(sb)
            })
        });
        Ok(json!({
            "code": code,
            "name": name,
            "holding": holdings.into_iter().next().unwrap_or(Value::Null),
            "trades": trades,
        }))
    }

    #[allow(clippy::too_many_lines)]
    pub fn get_realized_summary(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Value, AnalyticsError> {
        let con = self.connect()?;
        let official_rows = if !start_date.trim().is_empty() && !end_date.trim().is_empty() {
            query_to_json_objects(
                &con,
                "SELECT s.*, COALESCE(c.name, s.code) AS name
                 FROM profit_loss_summaries s
                 LEFT JOIN contracts c ON c.code = s.code
                 WHERE s.begin_date = ? AND s.end_date = ?
                 ORDER BY s.pnl DESC",
                &[
                    duckdb::types::Value::Text(start_date.trim().to_string()),
                    duckdb::types::Value::Text(end_date.trim().to_string()),
                ],
            )?
        } else {
            query_to_json_objects(
                &con,
                "WITH latest_range AS (
                    SELECT begin_date, end_date
                    FROM profit_loss_summaries
                    ORDER BY updated_at DESC
                    LIMIT 1
                )
                SELECT s.*, COALESCE(c.name, s.code) AS name
                FROM profit_loss_summaries s
                JOIN latest_range lr ON lr.begin_date = s.begin_date AND lr.end_date = s.end_date
                LEFT JOIN contracts c ON c.code = s.code
                ORDER BY s.pnl DESC",
                &[],
            )?
        };

        if !official_rows.is_empty() {
            let mut total_entry = 0.0;
            let mut total_cover = 0.0;
            let mut total_buy_cost = 0.0;
            let mut total_sell_cost = 0.0;
            let mut total_pnl = 0.0;
            let mut total_qty = 0_i64;
            for r in &official_rows {
                total_entry += r.get("entry_cost").and_then(Value::as_f64).unwrap_or(0.0);
                total_cover += r.get("cover_cost").and_then(Value::as_f64).unwrap_or(0.0);
                total_buy_cost += r.get("buy_cost").and_then(Value::as_f64).unwrap_or(0.0);
                total_sell_cost += r.get("sell_cost").and_then(Value::as_f64).unwrap_or(0.0);
                total_pnl += r.get("pnl").and_then(Value::as_f64).unwrap_or(0.0);
                total_qty += r.get("quantity").and_then(Value::as_i64).unwrap_or(0);
            }
            let b_date = official_rows[0]
                .get("begin_date")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let e_date = official_rows[0]
                .get("end_date")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let pnl_pct = if total_buy_cost.abs() > f64::EPSILON {
                100.0 * total_pnl / total_buy_cost
            } else {
                0.0
            };
            return Ok(json!({
                "source": "official",
                "begin_date": b_date,
                "end_date": e_date,
                "total": {
                    "quantity": total_qty,
                    "entry_amount": total_entry,
                    "cover_amount": total_cover,
                    "buy_cost": total_buy_cost,
                    "sell_cost": total_sell_cost,
                    "pnl": total_pnl,
                    "pnl_pct": pnl_pct,
                },
                "by_symbol": official_rows,
            }));
        }

        // Local fallback computed from v_realized_trades
        let by_symbol = self.get_symbol_ranking(start_date, end_date, "", "all")?;
        let mut total_buy_cost = 0.0;
        let mut total_sell_amt = 0.0;
        let mut total_pnl = 0.0;
        let mut total_qty = 0_i64;
        let mut mapped = Vec::with_capacity(by_symbol.len());
        for r in &by_symbol {
            let buy_cost = r.get("buy_cost").and_then(Value::as_f64).unwrap_or(0.0);
            let sell_amt = r.get("sell_amount").and_then(Value::as_f64).unwrap_or(0.0);
            let pnl = r.get("pnl").and_then(Value::as_f64).unwrap_or(0.0);
            let shares = r.get("shares").and_then(Value::as_i64).unwrap_or(0);
            let shares_f = r.get("shares").and_then(Value::as_f64).unwrap_or(0.0);
            total_buy_cost += buy_cost;
            total_sell_amt += sell_amt;
            total_pnl += pnl;
            total_qty += shares;
            mapped.push(json!({
                "code": r.get("code").cloned().unwrap_or(Value::Null),
                "name": r.get("name").cloned().unwrap_or(Value::Null),
                "cond": "All",
                "quantity": shares,
                "entry_price": if shares_f > 0.0 { buy_cost / shares_f } else { 0.0 },
                "cover_price": if shares_f > 0.0 { sell_amt / shares_f } else { 0.0 },
                "entry_cost": buy_cost,
                "cover_cost": sell_amt,
                "buy_cost": buy_cost,
                "sell_cost": sell_amt,
                "pnl": pnl,
                "pnl_pct": r.get("return_pct").and_then(Value::as_f64).unwrap_or(0.0),
            }));
        }
        let pnl_pct = if total_buy_cost.abs() > f64::EPSILON {
            100.0 * total_pnl / total_buy_cost
        } else {
            0.0
        };
        Ok(json!({
            "source": "local_computed",
            "begin_date": start_date,
            "end_date": end_date,
            "total": {
                "quantity": total_qty,
                "entry_amount": total_buy_cost,
                "cover_amount": total_sell_amt,
                "buy_cost": total_buy_cost,
                "sell_cost": total_sell_amt,
                "pnl": total_pnl,
                "pnl_pct": pnl_pct,
            },
            "by_symbol": mapped,
        }))
    }

    // ---------------- Tab 4: Watchlists ----------------
    pub fn get_watchlists_with_snapshots(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        let mut w_rows = query_to_json_objects(
            &con,
            "SELECT id, name, sort_order, created_at, updated_at FROM watchlists ORDER BY sort_order, id",
            &[],
        )?;
        let i_rows = query_to_json_objects(
            &con,
            "SELECT
                wi.watchlist_id,
                wi.region,
                wi.security_type,
                wi.code,
                COALESCE(NULLIF(cc.name, ''), NULLIF(c.name, ''), NULLIF(wi.note, ''), wi.code) AS name,
                wi.note,
                wi.sort_order,
                wi.added_at,
                ms.exchange AS snap_exchange,
                ms.ts AS snap_ts,
                ms.trade_date AS snap_trade_date,
                ms.session AS snap_session,
                ms.open AS snap_open,
                ms.high AS snap_high,
                ms.low AS snap_low,
                ms.close AS snap_close,
                ms.reference AS snap_reference,
                ms.change_price AS snap_change_price,
                ms.change_rate AS snap_change_rate,
                ms.change_type AS snap_change_type,
                ms.total_volume AS snap_total_volume,
                ms.total_amount AS snap_total_amount,
                ms.volume_ratio AS snap_volume_ratio,
                ms.buy_price AS snap_buy_price,
                ms.sell_price AS snap_sell_price,
                ms.ext_close AS snap_ext_close,
                ms.updated_at AS snap_updated_at
            FROM watchlist_items wi
            LEFT JOIN contract_catalog cc
                ON cc.region = wi.region AND cc.security_type = wi.security_type AND cc.code = wi.code
            LEFT JOIN contracts c
                ON wi.region = 'TW' AND c.code = wi.code
            LEFT JOIN market_snapshots ms
                ON ms.region = wi.region AND ms.security_type = wi.security_type AND ms.code = wi.code
            ORDER BY wi.watchlist_id ASC, wi.sort_order ASC, wi.added_at ASC",
            &[],
        )?;

        let mut grouped: HashMap<i64, Vec<Value>> = HashMap::new();
        for row in i_rows {
            let wl_id = row.get("watchlist_id").and_then(Value::as_i64).unwrap_or(0);
            let snapshot = if row.get("snap_ts").is_some_and(|v| !v.is_null()) {
                json!({
                    "region": row.get("region").cloned().unwrap_or(Value::Null),
                    "security_type": row.get("security_type").cloned().unwrap_or(Value::Null),
                    "code": row.get("code").cloned().unwrap_or(Value::Null),
                    "exchange": row.get("snap_exchange").cloned().unwrap_or(Value::Null),
                    "ts": row.get("snap_ts").cloned().unwrap_or(Value::Null),
                    "trade_date": row.get("snap_trade_date").cloned().unwrap_or(Value::Null),
                    "session": row.get("snap_session").cloned().unwrap_or(Value::Null),
                    "open": row.get("snap_open").cloned().unwrap_or(Value::Null),
                    "high": row.get("snap_high").cloned().unwrap_or(Value::Null),
                    "low": row.get("snap_low").cloned().unwrap_or(Value::Null),
                    "close": row.get("snap_close").cloned().unwrap_or(Value::Null),
                    "reference": row.get("snap_reference").cloned().unwrap_or(Value::Null),
                    "change_price": row.get("snap_change_price").cloned().unwrap_or(Value::Null),
                    "change_rate": row.get("snap_change_rate").cloned().unwrap_or(Value::Null),
                    "change_type": row.get("snap_change_type").cloned().unwrap_or(Value::Null),
                    "total_volume": row.get("snap_total_volume").cloned().unwrap_or(Value::Null),
                    "total_amount": row.get("snap_total_amount").cloned().unwrap_or(Value::Null),
                    "volume_ratio": row.get("snap_volume_ratio").cloned().unwrap_or(Value::Null),
                    "buy_price": row.get("snap_buy_price").cloned().unwrap_or(Value::Null),
                    "sell_price": row.get("snap_sell_price").cloned().unwrap_or(Value::Null),
                    "ext_close": row.get("snap_ext_close").cloned().unwrap_or(Value::Null),
                    "updated_at": row.get("snap_updated_at").cloned().unwrap_or(Value::Null),
                })
            } else {
                Value::Null
            };

            grouped.entry(wl_id).or_default().push(json!({
                "watchlist_id": wl_id,
                "region": row.get("region").cloned().unwrap_or(Value::Null),
                "security_type": row.get("security_type").cloned().unwrap_or(Value::Null),
                "code": row.get("code").cloned().unwrap_or(Value::Null),
                "name": row.get("name").cloned().unwrap_or(Value::Null),
                "note": row.get("note").cloned().unwrap_or(Value::Null),
                "sort_order": row.get("sort_order").cloned().unwrap_or(Value::Null),
                "added_at": row.get("added_at").cloned().unwrap_or(Value::Null),
                "snapshot": snapshot,
            }));
        }

        for w in &mut w_rows {
            if let Some(obj) = w.as_object_mut() {
                let id = obj.get("id").and_then(Value::as_i64).unwrap_or(0);
                let items = grouped.remove(&id).unwrap_or_default();
                obj.insert("items".to_string(), Value::Array(items));
            }
        }
        Ok(w_rows)
    }

    // ---------------- Tab 5: Contracts & K-Bars ----------------
    pub fn search_contracts(
        &self,
        q: &str,
        region: &str,
        security_type: &str,
        limit: i64,
    ) -> Result<Vec<Value>, AnalyticsError> {
        let kw = q.trim();
        let reg = region.trim().to_uppercase();
        let sec = security_type.trim().to_uppercase();

        let mut clauses: Vec<&'static str> = Vec::new();
        let mut params: Vec<duckdb::types::Value> = Vec::new();
        if !reg.is_empty() {
            clauses.push("region = ?");
            params.push(duckdb::types::Value::Text(reg));
        }
        if !sec.is_empty() {
            clauses.push("security_type = ?");
            params.push(duckdb::types::Value::Text(sec));
        }
        if !kw.is_empty() {
            clauses.push("(LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?))");
            let like = format!("%{kw}%");
            params.push(duckdb::types::Value::Text(like.clone()));
            params.push(duckdb::types::Value::Text(like));
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        params.push(duckdb::types::Value::Text(kw.to_string()));
        params.push(duckdb::types::Value::BigInt(limit.clamp(1, 200)));

        let con = self.connect()?;
        let sql = format!(
            "WITH combined AS (
                SELECT
                    region, security_type, code, exchange, name, category, currency,
                    reference, day_trade, industry_l1, industry_l2, fund_category
                FROM contract_catalog
                UNION ALL
                SELECT
                    'TW' AS region, 'STK' AS security_type, c.code, c.exchange, c.name,
                    c.category, 'TWD' AS currency, c.reference, '' AS day_trade,
                    '' AS industry_l1, '' AS industry_l2, '' AS fund_category
                FROM contracts c
                WHERE NOT EXISTS (
                    SELECT 1 FROM contract_catalog cc
                    WHERE cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = c.code
                )
            )
            SELECT *
            FROM combined
            {where_sql}
            ORDER BY
                CASE WHEN LOWER(code) = LOWER(?) THEN 0 ELSE 1 END,
                region ASC,
                code ASC
            LIMIT ?"
        );
        query_to_json_objects(&con, &sql, &params)
    }

    #[allow(clippy::too_many_lines)]
    pub fn get_contract_info(
        &self,
        region: &str,
        code: &str,
        security_type: &str,
    ) -> Result<Option<Value>, AnalyticsError> {
        let reg = region.trim().to_uppercase();
        let norm_code = code.trim().to_uppercase();
        let sec = security_type.trim().to_uppercase();

        let con = self.connect()?;
        let cc_rows = if sec.is_empty() {
            query_to_json_objects(
                &con,
                "SELECT * FROM contract_catalog WHERE region = ? AND code = ? LIMIT 1",
                &[
                    duckdb::types::Value::Text(reg.clone()),
                    duckdb::types::Value::Text(norm_code.clone()),
                ],
            )?
        } else {
            query_to_json_objects(
                &con,
                "SELECT * FROM contract_catalog WHERE region = ? AND security_type = ? AND code = ? LIMIT 1",
                &[
                    duckdb::types::Value::Text(reg.clone()),
                    duckdb::types::Value::Text(sec.clone()),
                    duckdb::types::Value::Text(norm_code.clone()),
                ],
            )?
        };

        let mut base = cc_rows.into_iter().next();
        if base.is_none() && reg == "TW" {
            let legacy_rows = query_to_json_objects(
                &con,
                "SELECT * FROM contracts WHERE code = ? LIMIT 1",
                &[duckdb::types::Value::Text(norm_code.clone())],
            )?;
            if let Some(c) = legacy_rows.into_iter().next() {
                base = Some(json!({
                    "region": "TW",
                    "security_type": "STK",
                    "code": c.get("code").cloned().unwrap_or(Value::Null),
                    "exchange": c.get("exchange").cloned().unwrap_or(Value::Null),
                    "name": c.get("name").cloned().unwrap_or(Value::Null),
                    "category": c.get("category").cloned().unwrap_or(Value::Null),
                    "currency": "TWD",
                    "reference": c.get("reference").cloned().unwrap_or(Value::Null),
                    "updated_at": c.get("updated_at").cloned().unwrap_or(Value::Null),
                }));
            }
        }

        let Some(mut base_val) = base else {
            return Ok(None);
        };

        let resolved_sec = base_val
            .get("security_type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || {
                    if sec.is_empty() {
                        "STK".to_string()
                    } else {
                        sec
                    }
                },
                str::to_string,
            );

        let snap = query_to_json_objects(
            &con,
            "SELECT * FROM market_snapshots WHERE region = ? AND security_type = ? AND code = ? LIMIT 1",
            &[
                duckdb::types::Value::Text(reg),
                duckdb::types::Value::Text(resolved_sec),
                duckdb::types::Value::Text(norm_code.clone()),
            ],
        )?
        .into_iter()
        .next();

        let credit = query_to_json_objects(
            &con,
            "SELECT * FROM credit_enquires WHERE code = ? LIMIT 1",
            &[duckdb::types::Value::Text(norm_code.clone())],
        )?
        .into_iter()
        .next();

        let short_source = query_to_json_objects(
            &con,
            "SELECT * FROM short_stock_sources WHERE code = ? LIMIT 1",
            &[duckdb::types::Value::Text(norm_code.clone())],
        )?
        .into_iter()
        .next();

        let punish = query_to_json_objects(
            &con,
            "SELECT * FROM regulatory_punish WHERE code = ? ORDER BY end_date DESC LIMIT 5",
            &[duckdb::types::Value::Text(norm_code.clone())],
        )?;
        let notice = query_to_json_objects(
            &con,
            "SELECT * FROM regulatory_notice WHERE code = ? ORDER BY announced_date DESC LIMIT 5",
            &[duckdb::types::Value::Text(norm_code)],
        )?;

        if let Some(obj) = base_val.as_object_mut() {
            obj.insert("snapshot".to_string(), snap.unwrap_or(Value::Null));
            obj.insert("credit".to_string(), credit.unwrap_or(Value::Null));
            obj.insert(
                "short_stock_source".to_string(),
                short_source.unwrap_or(Value::Null),
            );
            obj.insert("punish".to_string(), Value::Array(punish));
            obj.insert("notice".to_string(), Value::Array(notice));
        }
        Ok(Some(base_val))
    }

    pub fn get_kbars_resampled(&self, query: &KBarQuery) -> Result<Vec<Value>, AnalyticsError> {
        let reg = query.region.trim().to_uppercase();
        let norm_code = query.code.trim().to_uppercase();
        let bucket_expr = match query.interval.to_lowercase().as_str() {
            "1m" => "INTERVAL '1 minute'",
            "5m" => "INTERVAL '5 minutes'",
            "15m" => "INTERVAL '15 minutes'",
            "30m" => "INTERVAL '30 minutes'",
            "60m" | "1h" => "INTERVAL '60 minutes'",
            _ => "INTERVAL '1 day'",
        };
        let ts_expr = "TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))";

        let mut clauses = vec!["region = ?".to_string(), "code = ?".to_string()];
        let mut params = vec![
            duckdb::types::Value::Text(reg.clone()),
            duckdb::types::Value::Text(reg),
            duckdb::types::Value::Text(norm_code),
        ];
        if !query.start.trim().is_empty() {
            clauses.push(format!("strftime({ts_expr}, '%Y-%m-%d') >= ?"));
            let start_10: String = query.start.trim().chars().take(10).collect();
            params.push(duckdb::types::Value::Text(start_10));
        }
        if !query.end.trim().is_empty() {
            clauses.push(format!("strftime({ts_expr}, '%Y-%m-%d') <= ?"));
            let end_10: String = query.end.trim().chars().take(10).collect();
            params.push(duckdb::types::Value::Text(end_10));
        }
        params.push(duckdb::types::Value::BigInt(query.limit.clamp(1, 2000)));
        let where_sql = format!("WHERE {}", clauses.join(" AND "));

        let con = self.connect()?;
        let sql = format!(
            "WITH resampled AS (
                SELECT
                    time_bucket({bucket_expr}, {ts_expr}) AS bucket_ts,
                    arg_min(open, ts) AS open,
                    MAX(high) AS high,
                    MIN(low) AS low,
                    arg_max(close, ts) AS close,
                    SUM(volume) AS volume,
                    SUM(amount) AS amount,
                    CASE
                        WHEN SUM(volume) > 0 AND SUM(amount) > 0
                        THEN SUM(amount) / NULLIF(SUM(volume) * CASE WHEN ? = 'TW' THEN 1000.0 ELSE 1.0 END, 0)
                        ELSE arg_max(close, ts)
                    END AS vwap
                FROM kbars
                {where_sql}
                GROUP BY 1
                ORDER BY 1 DESC
                LIMIT ?
            )
            SELECT
                CAST(epoch_ms(bucket_ts) AS BIGINT) * 1000000 AS ts,
                strftime(bucket_ts, '%Y-%m-%d %H:%M:%S') AS time,
                open,
                high,
                low,
                close,
                volume,
                amount,
                ROUND(vwap, 4) AS vwap
            FROM resampled
            ORDER BY bucket_ts ASC"
        );
        query_to_json_objects(&con, &sql, &params)
    }

    // ---------------- Tab 6: Market Radar ----------------
    pub fn get_index_components(&self, index_code: &str) -> Result<Value, AnalyticsError> {
        let idx = index_code.trim().to_uppercase();
        let con = self.connect()?;
        let industries = query_to_json_objects(
            &con,
            "SELECT *
             FROM index_industry_groups
             WHERE index_code = ?
             ORDER BY points DESC NULLS LAST, reference_weight_ppm DESC NULLS LAST",
            &[duckdb::types::Value::Text(idx.clone())],
        )?;
        let components = query_to_json_objects(
            &con,
            "SELECT
                ic.*,
                COALESCE(cc.name, c.name, ic.code) AS name
             FROM index_components_snapshot ic
             LEFT JOIN contract_catalog cc
                ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ic.code
             LEFT JOIN contracts c ON c.code = ic.code
             WHERE ic.index_code = ?
             ORDER BY ABS(COALESCE(ic.points, 0.0)) DESC, ic.reference_weight_ppm DESC NULLS LAST",
            &[duckdb::types::Value::Text(idx.clone())],
        )?;

        let calculated_at = industries
            .first()
            .and_then(|r| r.get("calculated_at").and_then(Value::as_str))
            .or_else(|| {
                components
                    .first()
                    .and_then(|r| r.get("calculated_at").and_then(Value::as_str))
            })
            .unwrap_or_default()
            .to_string();

        let top_contributors: Vec<Value> = components.iter().take(25).cloned().collect();
        Ok(json!({
            "index_code": idx,
            "calculated_at": calculated_at,
            "industries": industries,
            "top_contributors": top_contributors,
            "components": components,
        }))
    }

    pub fn get_scanners(
        &self,
        scanner_type: &str,
        date: &str,
        limit: i64,
    ) -> Result<Value, AnalyticsError> {
        let con = self.connect()?;
        let target_date = if date.trim().is_empty() {
            con.query_row(
                "SELECT COALESCE(MAX(trade_date), '') FROM scanner_snapshots WHERE scanner_type = ?",
                [scanner_type],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
        } else {
            date.trim().to_string()
        };

        if target_date.is_empty() {
            return Ok(json!({
                "scanner_type": scanner_type,
                "trade_date": "",
                "items": [],
            }));
        }

        let items = query_to_json_objects(
            &con,
            "SELECT *
             FROM scanner_snapshots
             WHERE scanner_type = ? AND trade_date = ?
             ORDER BY rank_pos ASC
             LIMIT ?",
            &[
                duckdb::types::Value::Text(scanner_type.to_string()),
                duckdb::types::Value::Text(target_date.clone()),
                duckdb::types::Value::BigInt(limit.clamp(1, 200)),
            ],
        )?;

        Ok(json!({
            "scanner_type": scanner_type,
            "trade_date": target_date,
            "items": items,
        }))
    }

    pub fn get_daily_quotes(&self, query: &DailyQuotesQuery) -> Result<Value, AnalyticsError> {
        let order_sql = match query.sort_by.as_str() {
            "volume_desc" | "volume" => "dq.volume DESC",
            "amplitude_desc" | "amplitude" => "amplitude_pct DESC",
            "change_desc" => "change_pct DESC",
            "close_desc" | "close" => "dq.close DESC",
            "code_asc" => "dq.code ASC",
            _ => "dq.amount DESC",
        };
        let con = self.connect()?;

        let target_date = if query.date.trim().is_empty() {
            con.query_row(
                "SELECT COALESCE(MAX(trade_date), '') FROM daily_quotes",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
        } else {
            query.date.trim().to_string()
        };

        if target_date.is_empty() {
            return Ok(json!({
                "trade_date": "",
                "total": 0,
                "breadth": Value::Null,
                "items": [],
            }));
        }

        let mut clauses = vec!["dq.trade_date = ?"];
        let mut params = vec![duckdb::types::Value::Text(target_date.clone())];
        let kw = query.keyword.trim();
        if !kw.is_empty() {
            clauses.push(
                "(LOWER(dq.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, dq.code)) LIKE LOWER(?))",
            );
            let like = format!("%{kw}%");
            params.push(duckdb::types::Value::Text(like.clone()));
            params.push(duckdb::types::Value::Text(like));
        }
        if query.min_amount > 0.0 {
            clauses.push("dq.amount >= ?");
            params.push(duckdb::types::Value::Double(query.min_amount));
        }
        if query.min_amplitude > 0.0 {
            clauses.push("100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0) >= ?");
            params.push(duckdb::types::Value::Double(query.min_amplitude));
        }
        let where_sql = format!("WHERE {}", clauses.join(" AND "));

        let cnt_sql = format!(
            "SELECT COUNT(*) FROM daily_quotes dq LEFT JOIN contracts c ON c.code = dq.code {where_sql}"
        );
        let mut cnt_stmt = con.prepare(&cnt_sql)?;
        let total: i64 = cnt_stmt.query_row(params_from_iter(params.iter()), |r| r.get(0))?;

        let mut list_params = params;
        list_params.push(duckdb::types::Value::BigInt(query.limit.clamp(1, 2500)));
        let list_sql = format!(
            "SELECT
                dq.trade_date,
                dq.code,
                COALESCE(cc.name, c.name, dq.code) AS name,
                dq.open,
                dq.high,
                dq.low,
                dq.close,
                dq.volume,
                dq.transactions,
                dq.amount,
                ROUND(100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0), 2) AS amplitude_pct,
                ROUND(100.0 * (dq.close - dq.open) / NULLIF(dq.open, 0), 2) AS change_pct,
                dq.synced_at
            FROM daily_quotes dq
            LEFT JOIN contracts c ON c.code = dq.code
            LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = dq.code
            {where_sql}
            ORDER BY {order_sql}
            LIMIT ?"
        );
        let items = query_to_json_objects(&con, &list_sql, &list_params)?;

        let breadth = query_to_json_objects(
            &con,
            "SELECT * FROM v_daily_market_breadth WHERE trade_date = ? LIMIT 1",
            &[duckdb::types::Value::Text(target_date.clone())],
        )?
        .into_iter()
        .next();

        Ok(json!({
            "trade_date": target_date,
            "total": total,
            "breadth": breadth.unwrap_or(Value::Null),
            "items": items,
        }))
    }

    // ---------------- Tab 7: Risk & Credit ----------------
    pub fn get_risk_radar(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT * FROM v_portfolio_risk_radar ORDER BY risk_priority ASC, code ASC",
            &[],
        )
    }

    pub fn get_punish_list(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT
                p.*,
                COALESCE(cc.name, c.name, p.code) AS name,
                EXISTS (SELECT 1 FROM positions pos WHERE pos.code = p.code) AS is_held,
                EXISTS (
                    SELECT 1 FROM watchlist_items wi
                    WHERE wi.region = 'TW' AND wi.security_type = 'STK' AND wi.code = p.code
                ) AS is_watched
            FROM regulatory_punish p
            LEFT JOIN contracts c ON c.code = p.code
            LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = p.code
            ORDER BY is_held DESC, is_watched DESC, p.end_date DESC, p.code ASC",
            &[],
        )
    }

    pub fn get_notice_list(&self) -> Result<Vec<Value>, AnalyticsError> {
        let con = self.connect()?;
        query_to_json_objects(
            &con,
            "SELECT
                n.*,
                COALESCE(cc.name, c.name, n.code) AS name,
                EXISTS (SELECT 1 FROM positions pos WHERE pos.code = n.code) AS is_held,
                EXISTS (
                    SELECT 1 FROM watchlist_items wi
                    WHERE wi.region = 'TW' AND wi.security_type = 'STK' AND wi.code = n.code
                ) AS is_watched
            FROM regulatory_notice n
            LEFT JOIN contracts c ON c.code = n.code
            LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = n.code
            ORDER BY is_held DESC, is_watched DESC, n.announced_date DESC, n.code ASC",
            &[],
        )
    }

    pub fn get_credit_list(&self, codes: Option<&[String]>) -> Result<Vec<Value>, AnalyticsError> {
        let clean: Vec<String> = codes
            .unwrap_or(&[])
            .iter()
            .map(|c| c.trim().to_uppercase())
            .filter(|c| !c.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();

        let con = self.connect()?;
        if clean.is_empty() {
            return query_to_json_objects(
                &con,
                "WITH all_codes AS (
                    SELECT code FROM credit_enquires
                    UNION
                    SELECT code FROM short_stock_sources
                )
                SELECT
                    ac.code,
                    COALESCE(cc.name, c.name, ac.code) AS name,
                    ce.update_time,
                    ce.system,
                    ce.margin_unit,
                    ce.short_unit,
                    ce.margin_loan_ratio,
                    ce.short_margin_ratio,
                    ce.synced_at AS credit_synced_at,
                    ss.short_stock_source,
                    ss.ts AS short_ts,
                    ss.synced_at AS short_synced_at
                FROM all_codes ac
                LEFT JOIN contracts c ON c.code = ac.code
                LEFT JOIN contract_catalog cc
                    ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ac.code
                LEFT JOIN credit_enquires ce ON ce.code = ac.code
                LEFT JOIN short_stock_sources ss ON ss.code = ac.code
                ORDER BY ac.code ASC",
                &[],
            );
        }

        let placeholders = vec!["?"; clean.len()].join(",");
        let sql = format!(
            "WITH all_codes AS (
                SELECT code FROM credit_enquires WHERE code IN ({placeholders})
                UNION
                SELECT code FROM short_stock_sources WHERE code IN ({placeholders})
            )
            SELECT
                ac.code,
                COALESCE(cc.name, c.name, ac.code) AS name,
                ce.update_time,
                ce.system,
                ce.margin_unit,
                ce.short_unit,
                ce.margin_loan_ratio,
                ce.short_margin_ratio,
                ce.synced_at AS credit_synced_at,
                ss.short_stock_source,
                ss.ts AS short_ts,
                ss.synced_at AS short_synced_at
            FROM all_codes ac
            LEFT JOIN contracts c ON c.code = ac.code
            LEFT JOIN contract_catalog cc
                ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ac.code
            LEFT JOIN credit_enquires ce ON ce.code = ac.code
            LEFT JOIN short_stock_sources ss ON ss.code = ac.code
            ORDER BY ac.code ASC"
        );
        let mut params: Vec<duckdb::types::Value> = Vec::with_capacity(clean.len() * 2);
        for c in &clean {
            params.push(duckdb::types::Value::Text(c.clone()));
        }
        for c in &clean {
            params.push(duckdb::types::Value::Text(c.clone()));
        }
        query_to_json_objects(&con, &sql, &params)
    }

    // ---------------- Tab 8: SQL Studio ----------------
    pub fn get_sql_presets_and_schema(&self) -> Result<Value, AnalyticsError> {
        let con = self.connect()?;
        let mut tables = Vec::with_capacity(SQLITE_TABLES.len());
        for name in SQLITE_TABLES {
            let cols = describe_relation(&con, name)?;
            tables.push(json!({ "name": name, "columns": cols }));
        }
        let mut views = Vec::with_capacity(ANALYTICS_VIEWS.len());
        for vname in ANALYTICS_VIEWS {
            let cols = describe_relation(&con, vname)?;
            views.push(json!({ "name": vname, "columns": cols }));
        }
        let presets: Vec<Value> = SQL_PRESETS
            .iter()
            .map(|(id, title, sql)| {
                json!({
                    "id": id,
                    "title": title,
                    "sql": sql,
                })
            })
            .collect();

        Ok(json!({
            "duckdb_version": duckdb_version(),
            "presets": presets,
            "tables": tables,
            "views": views,
        }))
    }

    pub fn run_custom_sql(&self, sql: &str, limit: usize) -> Result<Value, AnalyticsError> {
        let validated = validate_readonly_sql(sql)?;
        let safe_limit = limit.clamp(1, 2000);
        let t0 = Instant::now();
        let con = self.connect()?;
        let mut stmt = con.prepare(&validated)?;
        let mut rows_iter = stmt.query([])?;

        let col_count = rows_iter
            .as_ref()
            .map_or(0, duckdb::Statement::column_count);
        let columns: Vec<String> = rows_iter
            .as_ref()
            .map(duckdb::Statement::column_names)
            .unwrap_or_default();

        let mut rows: Vec<Value> = Vec::new();
        let mut truncated = false;
        while let Some(row) = rows_iter.next()? {
            if rows.len() >= safe_limit {
                truncated = true;
                break;
            }
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                vals.push(extract_cell_json(row, i));
            }
            rows.push(Value::Array(vals));
        }
        let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        Ok(json!({
            "columns": columns,
            "rows": rows,
            "row_count": rows.len(),
            "truncated": truncated,
            "elapsed_ms": elapsed_ms,
        }))
    }
}

fn describe_relation(con: &Connection, name: &str) -> Result<Vec<Value>, AnalyticsError> {
    let mut stmt = con.prepare(&format!("DESCRIBE {name}"))?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "name": r.get::<_, String>(0)?,
            "type": r.get::<_, String>(1)?,
        }))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn query_to_json_objects(
    con: &Connection,
    sql: &str,
    params: &[duckdb::types::Value],
) -> Result<Vec<Value>, AnalyticsError> {
    let mut stmt = con.prepare(sql)?;
    let mut rows = stmt.query(params_from_iter(params.iter()))?;
    let col_names = rows
        .as_ref()
        .map(duckdb::Statement::column_names)
        .unwrap_or_default();
    let col_count = col_names.len();

    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut map = Map::with_capacity(col_count);
        for (idx, col_name) in col_names.iter().enumerate() {
            map.insert(col_name.clone(), extract_cell_json(row, idx));
        }
        out.push(Value::Object(map));
    }
    Ok(out)
}

fn extract_cell_json(row: &Row<'_>, idx: usize) -> Value {
    match row.get_ref(idx) {
        Ok(vref) => value_ref_to_json(vref),
        Err(_) => Value::Null,
    }
}

fn json_float(v: f64) -> Value {
    Number::from_f64(v).map_or(Value::Null, Value::Number)
}

fn value_ref_to_json(vref: ValueRef<'_>) -> Value {
    match vref {
        ValueRef::Null => Value::Null,
        ValueRef::Boolean(b) => Value::Bool(b),
        ValueRef::TinyInt(v) => Value::from(v),
        ValueRef::SmallInt(v) => Value::from(v),
        ValueRef::Int(v) => Value::from(v),
        ValueRef::BigInt(v) => Value::from(v),
        ValueRef::HugeInt(v) => {
            if let Ok(i) = i64::try_from(v) {
                Value::from(i)
            } else {
                Value::String(v.to_string())
            }
        }
        ValueRef::UTinyInt(v) => Value::from(v),
        ValueRef::USmallInt(v) => Value::from(v),
        ValueRef::UInt(v) => Value::from(v),
        ValueRef::UBigInt(v) => Value::from(v),
        ValueRef::Float(v) => json_float(f64::from(v)),
        ValueRef::Double(v) => json_float(v),
        ValueRef::Decimal(d) => {
            let s = d.to_string();
            s.parse::<f64>()
                .ok()
                .and_then(Number::from_f64)
                .map_or(Value::String(s), Value::Number)
        }
        ValueRef::Timestamp(unit, val) => format_timestamp(unit, val),
        ValueRef::Date32(days) => {
            let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch");
            let date = epoch + chrono::Duration::days(i64::from(days));
            Value::String(date.format("%Y-%m-%d").to_string())
        }
        ValueRef::Time64(unit, val) => {
            let micros = match unit {
                TimeUnit::Second => val * 1_000_000,
                TimeUnit::Millisecond => val * 1_000,
                TimeUnit::Microsecond => val,
                TimeUnit::Nanosecond => val / 1_000,
            };
            let secs = u32::try_from((micros / 1_000_000).clamp(0, 86_399)).unwrap_or(0);
            let t = NaiveTime::from_num_seconds_from_midnight_opt(secs, 0)
                .unwrap_or(NaiveTime::MIN);
            Value::String(t.format("%H:%M:%S").to_string())
        }
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Value::String(String::from_utf8_lossy(bytes).into_owned())
        }
        other => Value::String(format!("{other:?}")),
    }
}

fn format_timestamp(unit: TimeUnit, val: i64) -> Value {
    let dt = match unit {
        TimeUnit::Second => DateTime::<Utc>::from_timestamp(val, 0),
        TimeUnit::Millisecond => DateTime::<Utc>::from_timestamp_millis(val),
        TimeUnit::Microsecond => DateTime::<Utc>::from_timestamp_micros(val),
        TimeUnit::Nanosecond => Some(DateTime::<Utc>::from_timestamp_nanos(val)),
    };
    match dt {
        Some(ts) => Value::String(ts.format("%Y-%m-%dT%H:%M:%S").to_string()),
        None => Value::from(val),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{KBarRow, Storage};

    #[test]
    fn validates_readonly_sql_strictly() {
        assert!(validate_readonly_sql("SELECT 1").is_ok());
        assert!(validate_readonly_sql("  WITH a AS (SELECT 1) SELECT * FROM a; ").is_ok());
        assert!(validate_readonly_sql("SELECT 'DROP TABLE x' AS s").is_ok());
        assert!(validate_readonly_sql("-- comment\nSELECT 1").is_ok());

        for bad in [
            "",
            "   ",
            "DROP TABLE profit_loss",
            "INSERT INTO meta VALUES ('a', 'b')",
            "UPDATE meta SET value = 'x'",
            "DELETE FROM meta",
            "ATTACH 'x.db' AS y",
            "SELECT 1; SELECT 2",
            "PRAGMA database_list",
            "CREATE TABLE evil (id INT)",
        ] {
            assert!(
                validate_readonly_sql(bad).is_err(),
                "expected error for SQL: {bad}"
            );
        }
    }

    #[test]
    fn duckdb_2_0_1_presets_and_kbar_time_bucket_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("dahow.db");
        let storage = Storage::new(&db).expect("Storage::new");
        storage
            .upsert_kbars(&[
                KBarRow {
                    region: "TW".to_string(),
                    code: "2330".to_string(),
                    ts: 1_735_693_200_000_000_000, // 2025-01-01 01:00:00 UTC
                    open: 1000.0,
                    high: 1010.0,
                    low: 995.0,
                    close: 1005.0,
                    volume: 10,
                    amount: 10_050_000.0,
                    session: 0,
                },
                KBarRow {
                    region: "TW".to_string(),
                    code: "2330".to_string(),
                    ts: 1_735_693_500_000_000_000, // +5m
                    open: 1005.0,
                    high: 1020.0,
                    low: 1000.0,
                    close: 1015.0,
                    volume: 20,
                    amount: 20_300_000.0,
                    session: 0,
                },
            ])
            .expect("upsert_kbars");

        let engine = AnalyticsEngine::new(&db);
        let ver = duckdb_version();
        assert!(ver.contains("2.0"), "unexpected DuckDB version: {ver}");

        // Execute all 10 SQL presets against DuckDB 2.0.1
        for (id, title, sql) in SQL_PRESETS {
            assert!(!title.contains("勝率"), "preset {id} title must not mention win rate");
            assert!(!sql.to_lowercase().contains("win_rate"), "preset {id} SQL must not contain win_rate");
            let res = engine
                .run_custom_sql(sql, 50)
                .unwrap_or_else(|e| panic!("preset {id} failed: {e}"));
            assert!(res.get("columns").is_some(), "preset {id} missing columns");
        }

        // Verify 15m time_bucket resampling merges the 2 bars into 1
        let bars = engine
            .get_kbars_resampled(&KBarQuery {
                code: "2330".to_string(),
                region: "TW".to_string(),
                start: String::new(),
                end: String::new(),
                interval: "15m".to_string(),
                limit: 100,
            })
            .expect("get_kbars_resampled");
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].get("open").and_then(Value::as_f64), Some(1000.0));
        assert_eq!(bars[0].get("high").and_then(Value::as_f64), Some(1020.0));
        assert_eq!(bars[0].get("close").and_then(Value::as_f64), Some(1015.0));
        assert_eq!(bars[0].get("volume").and_then(Value::as_i64), Some(30));
    }
}
