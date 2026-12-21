"""DuckDB 2.0+ 唯讀分析引擎：掛載 SQLite 快取提供 4 大分析視圖、10 組無勝率範本與全站查詢。"""

from __future__ import annotations

import datetime as dt
import decimal
import re
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any, TypedDict

import duckdb

from dahow_backend.config import resolve_default_db_path

if TYPE_CHECKING:
    from collections.abc import Generator

DUCKDB_VERSION = duckdb.__version__


class ReadOnlySqlError(ValueError):
    """唯讀 DuckDB SQL 查詢驗證錯誤。"""

    @classmethod
    def empty(cls) -> ReadOnlySqlError:
        """建立空白 SQL 語句錯誤。"""
        return cls("請輸入 SQL 查詢語句")

    @classmethod
    def forbidden(cls, keyword: str) -> ReadOnlySqlError:
        """建立禁止寫入或系統命令之 SQL 關鍵字錯誤。"""
        return cls(f"僅允許唯讀查詢（禁止 {keyword}）")


class OverviewKpis(TypedDict):
    """總覽 KPI 統計資料（全面排除勝率指標）。"""

    trade_count: int
    symbol_count: int
    total_pnl: float
    total_cost: float
    total_sell_amount: float
    total_return_pct: float
    win_count: int
    loss_count: int
    gross_profit: float
    gross_loss: float
    profit_factor: float | None
    avg_win: float
    avg_loss: float
    total_fee: float
    total_tax: float
    avg_holding_days: float | None
    pos_count: int
    pos_cost: float
    pos_mv: float
    pos_pnl: float
    pos_ex_div: float
    pos_fee: float
    acc_balance: float | None
    last_balance_date: str


# 10 組內建 DuckDB 2.0+ 唯讀分析範本（嚴格不含勝率指標）
SQL_PRESETS: dict[str, tuple[str, str]] = {
    "monthly_pnl": (
        "月度已實現損益、報酬率與累計走勢",
        """SELECT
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
ORDER BY 1 DESC;""",
    ),
    "by_symbol": (
        "各標的已實現損益、報酬率與持有天數排行",
        """SELECT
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
ORDER BY 已實現損益 DESC;""",
    ),
    "holding_buckets": (
        "持有天數區間損益與報酬分布",
        """SELECT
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
ORDER BY 總損益 DESC;""",
    ),
    "dca_vs_lot": (
        "目前持股：零股／定期定額 vs 整張成本與含息報酬比較",
        """SELECT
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
ORDER BY pd.code, 買入類型;""",
    ),
    "buy_calendar": (
        "目前持股：各月投入資金分布",
        """SELECT
    strftime(CAST(buy_date AS DATE), '%Y-%m') AS 買入月份,
    COUNT(*) AS 買入筆數,
    COUNT(DISTINCT code) AS 標的數,
    ROUND(SUM(cost), 0) AS 投入金額,
    ROUND(SUM(fee), 0) AS 手續費,
    ROUND(SUM(pnl), 0) AS 該批未實現損益
FROM position_details
GROUP BY 1
ORDER BY 1 DESC;""",
    ),
    "portfolio_risk_radar": (
        "持股與自選股監理／籌碼風險雷達",
        """SELECT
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
ORDER BY risk_priority ASC, code ASC;""",
    ),
    "industry_structure": (
        "加權指數 32 產業點數貢獻與強弱廣度",
        """SELECT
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
ORDER BY points DESC;""",
    ),
    "kbar_15m_vwap": (
        "1 分 K 棒即時重採樣（15 分 K + VWAP，DuckDB time_bucket）",
        """SELECT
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
LIMIT 200;""",
    ),
    "market_top_turnover": (
        "全市場日行情高成交額與振幅篩選（daily_quotes）",
        """WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)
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
LIMIT 50;""",
    ),
    "net_worth_history": (
        "資產淨值與現金／持股配置走勢",
        """SELECT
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
ORDER BY snapshot_date DESC;""",
    ),
}

_SQLITE_TABLES: tuple[str, ...] = (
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
)

_ANALYTICS_VIEWS: tuple[str, ...] = (
    "v_realized_trades",
    "v_positions_enriched",
    "v_portfolio_risk_radar",
    "v_daily_market_breadth",
)

_ALLOWED_READ_PREFIXES: frozenset[str] = frozenset(
    {"SELECT", "WITH", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "SUMMARIZE", "VALUES", "FROM", "TABLE"}
)

_FORBIDDEN_SQL_KEYWORDS: frozenset[str] = frozenset(
    {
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
    }
)

_INTERVAL_BUCKET_MAP: dict[str, str] = {
    "1m": "INTERVAL '1 minute'",
    "5m": "INTERVAL '5 minutes'",
    "15m": "INTERVAL '15 minutes'",
    "30m": "INTERVAL '30 minutes'",
    "60m": "INTERVAL '60 minutes'",
    "1h": "INTERVAL '60 minutes'",
    "1d": "INTERVAL '1 day'",
}

_BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
_LINE_COMMENT_RE = re.compile(r"--[^\r\n]*")
_STRING_LITERAL_RE = re.compile(r"'(?:''|[^'])*'")


@dataclass(frozen=True)
class RealizedQuery:
    """已實現損益查詢與分頁篩選條件。"""

    start_date: str = ""
    end_date: str = ""
    keyword: str = ""
    pnl_filter: str = "all"
    sort_by: str = "date_desc"
    page: int = 1
    page_size: int = 50


@dataclass(frozen=True)
class KBarQuery:
    """K 棒重採樣查詢條件。"""

    code: str
    region: str = "TW"
    start: str = ""
    end: str = ""
    interval: str = "1d"
    limit: int = 1000


@dataclass(frozen=True)
class DailyQuotesQuery:
    """全市場每日行情篩選條件。"""

    date: str = ""
    keyword: str = ""
    min_amount: float = 0.0
    min_amplitude: float = 0.0
    sort_by: str = "amount_desc"
    limit: int = 100


def _json_safe(value: object) -> object:
    """將 DuckDB 回傳之 Python 數值／日期型別轉為 JSON 相容格式。"""
    if isinstance(value, decimal.Decimal):
        return float(value)
    if isinstance(value, (dt.datetime, dt.date)):
        return value.isoformat()
    if isinstance(value, bytes):
        return value.decode("utf-8", errors="replace")
    return value


def _validate_readonly_sql(sql: str) -> str:
    """嚴格驗證自訂 SQL 僅為唯讀查詢，防止多語句與 DML/DDL 注入。"""
    cleaned = (sql or "").strip()
    if not cleaned:
        raise ReadOnlySqlError.empty()

    stripped = _BLOCK_COMMENT_RE.sub(" ", cleaned)
    stripped = _LINE_COMMENT_RE.sub(" ", stripped)
    stripped_no_strings = _STRING_LITERAL_RE.sub("''", stripped).strip()
    if not stripped_no_strings:
        raise ReadOnlySqlError.empty()

    # 拒絕以分號串接多條敘述（允許單一尾隨分號）
    if ";" in stripped_no_strings.rstrip(";"):
        semicolon = ";"
        raise ReadOnlySqlError.forbidden(semicolon)

    tokens = re.findall(r"[A-Za-z_]+", stripped_no_strings)
    if not tokens:
        raise ReadOnlySqlError.empty()

    first_token = tokens[0].upper()
    if first_token not in _ALLOWED_READ_PREFIXES:
        raise ReadOnlySqlError.forbidden(first_token)

    for tok in tokens:
        upper = tok.upper()
        if upper in _FORBIDDEN_SQL_KEYWORDS:
            raise ReadOnlySqlError.forbidden(upper)

    return cleaned


class AnalyticsEngine:
    """基於 DuckDB 2.0+ 的唯讀分析查詢引擎（以 READ_ONLY 模式掛載 SQLite）。"""

    def __init__(self, db_path: Path | str | None = None) -> None:
        """初始化唯讀 DuckDB 分析引擎與目標 SQLite 路徑。"""
        self.db_path = Path(db_path) if db_path is not None else resolve_default_db_path()

    @contextmanager
    def _connect(self) -> Generator[duckdb.DuckDBPyConnection]:
        con = duckdb.connect(database=":memory:")
        try:
            safe_path = str(self.db_path).replace("'", "''")
            con.execute(f"ATTACH '{safe_path}' AS sdb (TYPE sqlite, READ_ONLY)")
            for tbl in _SQLITE_TABLES:
                con.execute(f"CREATE TEMP VIEW {tbl} AS SELECT * FROM sdb.{tbl}")  # noqa: S608
            self._create_analysis_views(con)
            yield con
        finally:
            con.close()

    @staticmethod
    def _create_analysis_views(con: duckdb.DuckDBPyConnection) -> None:
        con.execute(
            """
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
            FROM base
            """
        )

        con.execute(
            """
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
            LEFT JOIN latest_notice ln ON ln.code = p.code
            """
        )

        con.execute(
            """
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
            LEFT JOIN short_stock_sources ss ON ss.code = gs.code
            """
        )

        con.execute(
            """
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
            ORDER BY trade_date DESC
            """
        )

    @staticmethod
    def _build_realized_where(
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> tuple[str, list[Any]]:
        clauses: list[str] = []
        params: list[Any] = []
        if start_date:
            clauses.append("date >= ?")
            params.append(start_date)
        if end_date:
            clauses.append("date <= ?")
            params.append(end_date)
        kw = keyword.strip()
        if kw:
            clauses.append("(LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?))")
            like = f"%{kw}%"
            params.extend([like, like])
        if pnl_filter == "win":
            clauses.append("pnl > 0")
        elif pnl_filter == "loss":
            clauses.append("pnl < 0")
        where_sql = ("WHERE " + " AND ".join(clauses)) if clauses else ""
        return where_sql, params

    @staticmethod
    def _rows_to_dicts(cursor: duckdb.DuckDBPyConnection) -> list[dict[str, Any]]:
        if not cursor.description:
            return []
        cols = [str(d[0]) for d in cursor.description]
        return [{col: _json_safe(val) for col, val in zip(cols, row, strict=True)} for row in cursor.fetchall()]

    # ---------------- Tab 1: Overview & Account ----------------
    def get_overview_kpis(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> OverviewKpis:
        """計算總覽頁 KPI 指標（全面排除勝率）。"""
        where_sql, params = self._build_realized_where(start_date, end_date, keyword, pnl_filter)
        with self._connect() as con:
            r = con.execute(
                f"""
                SELECT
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
                {where_sql}
                """,  # noqa: S608
                params,
            ).fetchone()

            p = con.execute(
                """
                WITH pd AS (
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
                FROM ps, pd
                """
            ).fetchone()

            bal_row = con.execute(
                """
                SELECT acc_balance, snapshot_date
                FROM account_snapshots
                WHERE acc_balance IS NOT NULL
                ORDER BY snapshot_date DESC
                LIMIT 1
                """
            ).fetchone()

            meta_bal = con.execute(
                "SELECT key, value FROM meta WHERE key IN ('last_balance', 'last_balance_date')"
            ).fetchall()

        r_vals = r if r is not None else (0, 0, 0.0, 0.0, 0.0, 0, 0, 0.0, 0.0, None, None, 0.0, 0.0, None)
        p_vals = p if p is not None else (0, 0.0, 0.0, 0.0, 0.0, 0.0)
        meta_map = {str(k): str(v) for k, v in meta_bal}

        acc_balance: float | None = None
        last_balance_date = meta_map.get("last_balance_date", "")
        meta_balance_raw = meta_map.get("last_balance", "")
        if bal_row is not None and bal_row[0] is not None:
            acc_balance = float(bal_row[0])
            if not last_balance_date:
                last_balance_date = str(bal_row[1] or "")
        elif meta_balance_raw != "":
            try:
                acc_balance = float(meta_balance_raw)
            except ValueError:
                acc_balance = None

        total_cost = float(r_vals[3] or 0.0)
        total_pnl = float(r_vals[2] or 0.0)
        gross_profit = float(r_vals[7] or 0.0)
        gross_loss = float(r_vals[8] or 0.0)

        return {
            "trade_count": int(r_vals[0] or 0),
            "symbol_count": int(r_vals[1] or 0),
            "total_pnl": total_pnl,
            "total_cost": total_cost,
            "total_sell_amount": float(r_vals[4] or 0.0),
            "total_return_pct": (100.0 * total_pnl / total_cost) if total_cost else 0.0,
            "win_count": int(r_vals[5] or 0),
            "loss_count": int(r_vals[6] or 0),
            "gross_profit": gross_profit,
            "gross_loss": gross_loss,
            "profit_factor": (gross_profit / gross_loss) if gross_loss > 0 else None,
            "avg_win": float(r_vals[9]) if r_vals[9] is not None else 0.0,
            "avg_loss": float(r_vals[10]) if r_vals[10] is not None else 0.0,
            "total_fee": float(r_vals[11] or 0.0),
            "total_tax": float(r_vals[12] or 0.0),
            "avg_holding_days": float(r_vals[13]) if r_vals[13] is not None else None,
            "pos_count": int(p_vals[0] or 0),
            "pos_cost": float(p_vals[1] or 0.0),
            "pos_mv": float(p_vals[2] or 0.0),
            "pos_pnl": float(p_vals[3] or 0.0),
            "pos_ex_div": float(p_vals[4] or 0.0),
            "pos_fee": float(p_vals[5] or 0.0),
            "acc_balance": acc_balance,
            "last_balance_date": last_balance_date,
        }

    def get_monthly_pnl(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        """依月份統計已實現損益、月報酬率、稅費與累計走勢。"""
        where_sql, params = self._build_realized_where(start_date, end_date, keyword, pnl_filter)
        with self._connect() as con:
            cur = con.execute(
                f"""
                WITH m AS (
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
                ORDER BY month DESC
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_symbol_ranking(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        """依標的彙總已實現損益、報酬率、平均持有天數與稅費排行。"""
        where_sql, params = self._build_realized_where(start_date, end_date, keyword, pnl_filter)
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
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
                ORDER BY pnl DESC
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_net_worth_history(self) -> list[dict[str, Any]]:
        """查詢歷史資產淨值與持股水位走勢。"""
        with self._connect() as con:
            cur = con.execute(
                """
                SELECT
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
                ORDER BY snapshot_date ASC
                """
            )
            return self._rows_to_dicts(cur)

    def get_settlements(self) -> list[dict[str, Any]]:
        """查詢近期 T / T+1 / T+2 交割款。"""
        with self._connect() as con:
            cur = con.execute("SELECT t_day, date, amount, updated_at FROM settlements ORDER BY t_day ASC")
            return self._rows_to_dicts(cur)

    def get_account_balance(self) -> dict[str, Any]:
        """讀取最新快取之銀行帳戶餘額。"""
        with self._connect() as con:
            snap = con.execute(
                """
                SELECT acc_balance, snapshot_date, updated_at
                FROM account_snapshots
                WHERE acc_balance IS NOT NULL
                ORDER BY snapshot_date DESC
                LIMIT 1
                """
            ).fetchone()
            meta = dict(
                con.execute("SELECT key, value FROM meta WHERE key IN ('last_balance', 'last_balance_date')").fetchall()
            )
        if snap is not None:
            return {
                "acc_balance": float(snap[0]),
                "date": str(meta.get("last_balance_date") or snap[1] or ""),
                "updated_at": str(snap[2] or ""),
            }
        raw_bal = str(meta.get("last_balance") or "").strip()
        bal_val: float | None = None
        if raw_bal:
            try:
                bal_val = float(raw_bal)
            except ValueError:
                bal_val = None
        return {
            "acc_balance": bal_val,
            "date": str(meta.get("last_balance_date") or ""),
            "updated_at": "",
        }

    # ---------------- Tab 2: Positions & Tab 3: Realized ----------------
    def get_positions_with_details(self, keyword: str = "") -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        """查詢目前持股（含逐筆買入明細、籌碼與風險旗標）與近期交割款。"""
        kw = keyword.strip()
        where_sql = ""
        params: list[Any] = []
        if kw:
            where_sql = "WHERE LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?)"
            like = f"%{kw}%"
            params = [like, like]

        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT *
                FROM v_positions_enriched
                {where_sql}
                ORDER BY market_value DESC
                """,  # noqa: S608
                params,
            )
            positions = self._rows_to_dicts(cur)

            d_cur = con.execute(
                """
                SELECT
                    code, buy_date, quantity, cost, market_value, pnl,
                    fee, ex_dividends, interest, dseq, cond, direction
                FROM position_details
                ORDER BY code ASC, buy_date DESC, id DESC
                """
            )
            details = self._rows_to_dicts(d_cur)

            s_cur = con.execute("SELECT t_day, date, amount, updated_at FROM settlements ORDER BY t_day ASC")
            settlements = self._rows_to_dicts(s_cur)

        by_code: dict[str, list[dict[str, Any]]] = {}
        for d in details:
            by_code.setdefault(str(d["code"]), []).append(d)
        for p in positions:
            p["lots"] = by_code.get(str(p["code"]), [])

        return positions, settlements

    def get_positions_dca_vs_lot(self) -> list[dict[str, Any]]:
        """比較目前持股中零股／定期定額與整張之平均成本與含息報酬。"""
        with self._connect() as con:
            cur = con.execute(
                """
                SELECT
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
                ORDER BY pd.code ASC, lot_type ASC
                """
            )
            return self._rows_to_dicts(cur)

    def get_realized_trades(self, query: RealizedQuery | None = None) -> dict[str, Any]:
        """分頁查詢已實現損益紀錄（支援篩選與排序，不含勝率）。"""
        q = query or RealizedQuery()
        where_sql, params = self._build_realized_where(q.start_date, q.end_date, q.keyword, q.pnl_filter)
        order_map = {
            "date_desc": "date DESC, id DESC",
            "date_asc": "date ASC, id ASC",
            "pnl_desc": "pnl DESC, date DESC",
            "pnl_asc": "pnl ASC, date DESC",
            "ratio_desc": "return_pct DESC, date DESC",
            "ratio_asc": "return_pct ASC, date DESC",
            "return_desc": "return_pct DESC, date DESC",
            "return_asc": "return_pct ASC, date DESC",
        }
        order_sql = order_map.get(q.sort_by, "date DESC, id DESC")
        offset = max(0, (q.page - 1) * q.page_size)

        with self._connect() as con:
            cnt_row = con.execute(
                f"SELECT COUNT(*) FROM v_realized_trades {where_sql}",  # noqa: S608
                params,
            ).fetchone()
            total = int(cnt_row[0]) if cnt_row is not None else 0

            cur = con.execute(
                f"""
                SELECT *
                FROM v_realized_trades
                {where_sql}
                ORDER BY {order_sql}
                LIMIT ? OFFSET ?
                """,  # noqa: S608
                [*params, q.page_size, offset],
            )
            items = self._rows_to_dicts(cur)
        return {
            "total": total,
            "page": q.page,
            "page_size": q.page_size,
            "items": items,
        }

    def get_realized_trades_all(self, query: RealizedQuery | None = None, *, limit: int = 5000) -> list[dict[str, Any]]:
        """匯出用全量已實現損益查詢。"""
        base = query or RealizedQuery()
        result = self.get_realized_trades(
            RealizedQuery(
                start_date=base.start_date,
                end_date=base.end_date,
                keyword=base.keyword,
                pnl_filter=base.pnl_filter,
                sort_by=base.sort_by,
                page=1,
                page_size=limit,
            )
        )
        items: list[dict[str, Any]] = result["items"]
        return items

    def get_realized_trade_details(self, pl_id: int) -> list[dict[str, Any]]:
        """查詢單筆已實現損益對應的買入配對明細。"""
        with self._connect() as con:
            cur = con.execute(
                """
                SELECT
                    pl_id, buy_date, code, quantity, buy_price, cost, fee, tax,
                    ex_dividend_amt, interest, dseq, trade_type, cond
                FROM profit_loss_details
                WHERE pl_id = ?
                ORDER BY buy_date ASC, id ASC
                """,
                [pl_id],
            )
            return self._rows_to_dicts(cur)

    def get_realized_summary(self, start_date: str = "", end_date: str = "") -> dict[str, Any]:
        """查詢官方已實現損益彙總（若尚無官方同步資料則以本地 v_realized_trades 彙算對帳）。"""
        with self._connect() as con:
            if start_date and end_date:
                cur = con.execute(
                    """
                    SELECT s.*, COALESCE(c.name, s.code) AS name
                    FROM profit_loss_summaries s
                    LEFT JOIN contracts c ON c.code = s.code
                    WHERE s.begin_date = ? AND s.end_date = ?
                    ORDER BY s.pnl DESC
                    """,
                    [start_date, end_date],
                )
            else:
                cur = con.execute(
                    """
                    WITH latest_range AS (
                        SELECT begin_date, end_date
                        FROM profit_loss_summaries
                        ORDER BY updated_at DESC
                        LIMIT 1
                    )
                    SELECT s.*, COALESCE(c.name, s.code) AS name
                    FROM profit_loss_summaries s
                    JOIN latest_range lr ON lr.begin_date = s.begin_date AND lr.end_date = s.end_date
                    LEFT JOIN contracts c ON c.code = s.code
                    ORDER BY s.pnl DESC
                    """
                )
            official_rows = self._rows_to_dicts(cur)

        if official_rows:
            total_entry = sum(float(r["entry_cost"]) for r in official_rows)
            total_cover = sum(float(r["cover_cost"]) for r in official_rows)
            total_buy_cost = sum(float(r["buy_cost"]) for r in official_rows)
            total_sell_cost = sum(float(r["sell_cost"]) for r in official_rows)
            total_pnl = sum(float(r["pnl"]) for r in official_rows)
            total_qty = sum(int(r["quantity"]) for r in official_rows)
            return {
                "source": "official",
                "begin_date": str(official_rows[0]["begin_date"]),
                "end_date": str(official_rows[0]["end_date"]),
                "total": {
                    "quantity": total_qty,
                    "entry_amount": total_entry,
                    "cover_amount": total_cover,
                    "buy_cost": total_buy_cost,
                    "sell_cost": total_sell_cost,
                    "pnl": total_pnl,
                    "pnl_pct": (100.0 * total_pnl / total_buy_cost) if total_buy_cost else 0.0,
                },
                "by_symbol": official_rows,
            }

        # 本地彙算備援（離線可用）
        by_symbol = self.get_symbol_ranking(start_date=start_date, end_date=end_date)
        total_buy_cost = sum(float(r["buy_cost"] or 0.0) for r in by_symbol)
        total_sell_amt = sum(float(r["sell_amount"] or 0.0) for r in by_symbol)
        total_pnl = sum(float(r["pnl"] or 0.0) for r in by_symbol)
        total_qty = sum(int(r["shares"] or 0) for r in by_symbol)
        return {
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
                "pnl_pct": (100.0 * total_pnl / total_buy_cost) if total_buy_cost else 0.0,
            },
            "by_symbol": [
                {
                    "code": r["code"],
                    "name": r["name"],
                    "cond": "All",
                    "quantity": r["shares"],
                    "entry_price": (float(r["buy_cost"] or 0.0) / float(r["shares"])) if r["shares"] else 0.0,
                    "cover_price": (float(r["sell_amount"] or 0.0) / float(r["shares"])) if r["shares"] else 0.0,
                    "entry_cost": r["buy_cost"],
                    "cover_cost": r["sell_amount"],
                    "buy_cost": r["buy_cost"],
                    "sell_cost": r["sell_amount"],
                    "pnl": r["pnl"],
                    "pnl_pct": r["return_pct"] or 0.0,
                }
                for r in by_symbol
            ],
        }

    # ---------------- Tab 4: Watchlists ----------------
    def get_watchlists_with_snapshots(self) -> list[dict[str, Any]]:
        """取得所有本地自選股群組、標的與最新快取快照。"""
        with self._connect() as con:
            w_rows = self._rows_to_dicts(
                con.execute(
                    "SELECT id, name, sort_order, created_at, updated_at FROM watchlists ORDER BY sort_order, id"
                )
            )
            i_rows = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT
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
                    ORDER BY wi.watchlist_id ASC, wi.sort_order ASC, wi.added_at ASC
                    """
                )
            )

        grouped: dict[int, list[dict[str, Any]]] = {}
        for row in i_rows:
            wl_id = int(row["watchlist_id"])
            snapshot: dict[str, Any] | None = None
            if row["snap_ts"] is not None:
                snapshot = {
                    "exchange": row["snap_exchange"],
                    "ts": row["snap_ts"],
                    "trade_date": row["snap_trade_date"],
                    "session": row["snap_session"],
                    "open": row["snap_open"],
                    "high": row["snap_high"],
                    "low": row["snap_low"],
                    "close": row["snap_close"],
                    "reference": row["snap_reference"],
                    "change_price": row["snap_change_price"],
                    "change_rate": row["snap_change_rate"],
                    "change_type": row["snap_change_type"],
                    "total_volume": row["snap_total_volume"],
                    "total_amount": row["snap_total_amount"],
                    "volume_ratio": row["snap_volume_ratio"],
                    "buy_price": row["snap_buy_price"],
                    "sell_price": row["snap_sell_price"],
                    "ext_close": row["snap_ext_close"],
                    "updated_at": row["snap_updated_at"],
                }
            grouped.setdefault(wl_id, []).append(
                {
                    "watchlist_id": wl_id,
                    "region": row["region"],
                    "security_type": row["security_type"],
                    "code": row["code"],
                    "name": row["name"],
                    "note": row["note"],
                    "sort_order": row["sort_order"],
                    "added_at": row["added_at"],
                    "snapshot": snapshot,
                }
            )

        for w in w_rows:
            w["items"] = grouped.get(int(w["id"]), [])
        return w_rows

    # ---------------- Tab 5: Contracts & K-Bars ----------------
    def search_contracts(
        self,
        *,
        q: str = "",
        region: str = "",
        security_type: str = "",
        limit: int = 50,
    ) -> list[dict[str, Any]]:
        """搜尋本地跨市場商品主檔（contract_catalog + 向下相容 contracts）。"""
        kw = q.strip()
        reg = region.strip().upper()
        sec = security_type.strip().upper()
        clauses: list[str] = []
        params: list[Any] = []
        if reg:
            clauses.append("region = ?")
            params.append(reg)
        if sec:
            clauses.append("security_type = ?")
            params.append(sec)
        if kw:
            clauses.append("(LOWER(code) LIKE LOWER(?) OR LOWER(name) LIKE LOWER(?))")
            like = f"%{kw}%"
            params.extend([like, like])
        where_sql = ("WHERE " + " AND ".join(clauses)) if clauses else ""

        with self._connect() as con:
            cur = con.execute(
                f"""
                WITH combined AS (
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
                LIMIT ?
                """,  # noqa: S608
                [*params, kw, limit],
            )
            return self._rows_to_dicts(cur)

    def get_contract_info(
        self,
        region: str,
        code: str,
        *,
        security_type: str = "",
    ) -> dict[str, Any] | None:
        """查詢單一商品規格、最新快照、資券餘額與監理狀態。"""
        reg = region.strip().upper()
        norm_code = code.strip().upper()
        sec = security_type.strip().upper()

        with self._connect() as con:
            if sec:
                cc_cur = con.execute(
                    "SELECT * FROM contract_catalog WHERE region = ? AND security_type = ? AND code = ? LIMIT 1",
                    [reg, sec, norm_code],
                )
            else:
                cc_cur = con.execute(
                    "SELECT * FROM contract_catalog WHERE region = ? AND code = ? LIMIT 1",
                    [reg, norm_code],
                )
            cc_rows = self._rows_to_dicts(cc_cur)
            base: dict[str, Any] | None = cc_rows[0] if cc_rows else None

            if base is None and reg == "TW":
                c_rows = self._rows_to_dicts(con.execute("SELECT * FROM contracts WHERE code = ? LIMIT 1", [norm_code]))
                if c_rows:
                    c = c_rows[0]
                    base = {
                        "region": "TW",
                        "security_type": "STK",
                        "code": c["code"],
                        "exchange": c["exchange"],
                        "name": c["name"],
                        "category": c["category"],
                        "currency": "TWD",
                        "reference": c["reference"],
                        "updated_at": c["updated_at"],
                    }

            if base is None:
                return None

            resolved_sec = str(base.get("security_type") or sec or "STK")
            snap_rows = self._rows_to_dicts(
                con.execute(
                    "SELECT * FROM market_snapshots WHERE region = ? AND security_type = ? AND code = ? LIMIT 1",
                    [reg, resolved_sec, norm_code],
                )
            )
            credit_rows = self._rows_to_dicts(
                con.execute("SELECT * FROM credit_enquires WHERE code = ? LIMIT 1", [norm_code])
            )
            short_rows = self._rows_to_dicts(
                con.execute("SELECT * FROM short_stock_sources WHERE code = ? LIMIT 1", [norm_code])
            )
            punish_rows = self._rows_to_dicts(
                con.execute(
                    "SELECT * FROM regulatory_punish WHERE code = ? ORDER BY end_date DESC LIMIT 5",
                    [norm_code],
                )
            )
            notice_rows = self._rows_to_dicts(
                con.execute(
                    "SELECT * FROM regulatory_notice WHERE code = ? ORDER BY announced_date DESC LIMIT 5",
                    [norm_code],
                )
            )

        return {
            **base,
            "snapshot": snap_rows[0] if snap_rows else None,
            "credit": credit_rows[0] if credit_rows else None,
            "short_stock_source": short_rows[0] if short_rows else None,
            "punish": punish_rows,
            "notice": notice_rows,
        }

    def get_kbars_resampled(self, query: KBarQuery) -> list[dict[str, Any]]:
        """自 SQLite 1 分 K 棒以 DuckDB `time_bucket` 重採樣為指定週期並計算 VWAP。"""
        reg = query.region.strip().upper()
        norm_code = query.code.strip().upper()
        bucket_expr = _INTERVAL_BUCKET_MAP.get(query.interval.lower(), "INTERVAL '1 day'")

        ts_expr = "TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))"
        clauses = ["region = ?", "code = ?"]
        params: list[Any] = [reg, norm_code]
        if query.start:
            clauses.append(f"strftime({ts_expr}, '%Y-%m-%d') >= ?")
            params.append(query.start[:10])
        if query.end:
            clauses.append(f"strftime({ts_expr}, '%Y-%m-%d') <= ?")
            params.append(query.end[:10])
        where_sql = "WHERE " + " AND ".join(clauses)

        with self._connect() as con:
            cur = con.execute(
                f"""
                WITH resampled AS (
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
                ORDER BY bucket_ts ASC
                """,  # noqa: S608
                [reg, *params, query.limit],
            )
            return self._rows_to_dicts(cur)

    # ---------------- Tab 6: Market Radar ----------------
    def get_index_components(self, index_code: str = "IX0001") -> dict[str, Any]:
        """查詢大盤指數（IX0001 / IX0043）產業類股結構與權值貢獻成分股。"""
        idx = index_code.strip().upper()
        with self._connect() as con:
            industries = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT *
                    FROM index_industry_groups
                    WHERE index_code = ?
                    ORDER BY points DESC NULLS LAST, reference_weight_ppm DESC NULLS LAST
                    """,
                    [idx],
                )
            )
            components = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT
                        ic.*,
                        COALESCE(cc.name, c.name, ic.code) AS name
                    FROM index_components_snapshot ic
                    LEFT JOIN contract_catalog cc
                        ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ic.code
                    LEFT JOIN contracts c ON c.code = ic.code
                    WHERE ic.index_code = ?
                    ORDER BY ABS(COALESCE(ic.points, 0.0)) DESC, ic.reference_weight_ppm DESC NULLS LAST
                    """,
                    [idx],
                )
            )

        calculated_at = ""
        if industries:
            calculated_at = str(industries[0].get("calculated_at") or "")
        elif components:
            calculated_at = str(components[0].get("calculated_at") or "")

        return {
            "index_code": idx,
            "calculated_at": calculated_at,
            "industries": industries,
            "top_contributors": components[:25],
            "components": components,
        }

    def get_scanners(
        self,
        *,
        scanner_type: str = "AmountRank",
        date: str = "",
        limit: int = 100,
    ) -> dict[str, Any]:
        """查詢已快取之排行榜快照。"""
        with self._connect() as con:
            target_date = date.strip()
            if not target_date:
                row = con.execute(
                    "SELECT MAX(trade_date) FROM scanner_snapshots WHERE scanner_type = ?",
                    [scanner_type],
                ).fetchone()
                target_date = str(row[0] or "") if row is not None else ""

            if not target_date:
                return {"scanner_type": scanner_type, "trade_date": "", "items": []}

            cur = con.execute(
                """
                SELECT *
                FROM scanner_snapshots
                WHERE scanner_type = ? AND trade_date = ?
                ORDER BY rank_pos ASC
                LIMIT ?
                """,
                [scanner_type, target_date, limit],
            )
            items = self._rows_to_dicts(cur)
        return {"scanner_type": scanner_type, "trade_date": target_date, "items": items}

    def get_daily_quotes(self, query: DailyQuotesQuery | None = None) -> dict[str, Any]:
        """查詢與篩選全市場每日行情（daily_quotes）。"""
        q = query or DailyQuotesQuery()
        order_map = {
            "amount_desc": "dq.amount DESC",
            "amount": "dq.amount DESC",
            "volume_desc": "dq.volume DESC",
            "volume": "dq.volume DESC",
            "amplitude_desc": "amplitude_pct DESC",
            "amplitude": "amplitude_pct DESC",
            "change_desc": "change_pct DESC",
            "close_desc": "dq.close DESC",
            "close": "dq.close DESC",
            "code_asc": "dq.code ASC",
        }
        order_sql = order_map.get(q.sort_by, "dq.amount DESC")

        with self._connect() as con:
            target_date = q.date.strip()
            if not target_date:
                row = con.execute("SELECT MAX(trade_date) FROM daily_quotes").fetchone()
                target_date = str(row[0] or "") if row is not None else ""

            if not target_date:
                return {"trade_date": "", "total": 0, "breadth": None, "items": []}

            clauses = ["dq.trade_date = ?"]
            params: list[Any] = [target_date]
            kw = q.keyword.strip()
            if kw:
                clauses.append("(LOWER(dq.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, dq.code)) LIKE LOWER(?))")
                like = f"%{kw}%"
                params.extend([like, like])
            if q.min_amount > 0:
                clauses.append("dq.amount >= ?")
                params.append(q.min_amount)
            if q.min_amplitude > 0:
                clauses.append("100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0) >= ?")
                params.append(q.min_amplitude)
            where_sql = "WHERE " + " AND ".join(clauses)

            cnt_row = con.execute(
                f"""
                SELECT COUNT(*)
                FROM daily_quotes dq
                LEFT JOIN contracts c ON c.code = dq.code
                {where_sql}
                """,  # noqa: S608
                params,
            ).fetchone()
            total = int(cnt_row[0]) if cnt_row is not None else 0

            cur = con.execute(
                f"""
                SELECT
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
                LIMIT ?
                """,  # noqa: S608
                [*params, q.limit],
            )
            items = self._rows_to_dicts(cur)

            breadth_rows = self._rows_to_dicts(
                con.execute("SELECT * FROM v_daily_market_breadth WHERE trade_date = ? LIMIT 1", [target_date])
            )

        return {
            "trade_date": target_date,
            "total": total,
            "breadth": breadth_rows[0] if breadth_rows else None,
            "items": items,
        }

    # ---------------- Tab 7: Risk & Credit ----------------
    def get_risk_radar(self) -> list[dict[str, Any]]:
        """查詢持股與自選股之監理／籌碼風險雷達。"""
        with self._connect() as con:
            cur = con.execute("SELECT * FROM v_portfolio_risk_radar ORDER BY risk_priority ASC, code ASC")
            return self._rows_to_dicts(cur)

    def get_punish_list(self) -> list[dict[str, Any]]:
        """查詢全市場處置股並標記是否為使用者持股或自選股。"""
        with self._connect() as con:
            cur = con.execute(
                """
                SELECT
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
                ORDER BY is_held DESC, is_watched DESC, p.end_date DESC, p.code ASC
                """
            )
            return self._rows_to_dicts(cur)

    def get_notice_list(self) -> list[dict[str, Any]]:
        """查詢全市場注意股並標記是否為使用者持股或自選股。"""
        with self._connect() as con:
            cur = con.execute(
                """
                SELECT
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
                ORDER BY is_held DESC, is_watched DESC, n.announced_date DESC, n.code ASC
                """
            )
            return self._rows_to_dicts(cur)

    def get_credit_list(self, codes: list[str] | None = None) -> list[dict[str, Any]]:
        """查詢已快取之資券餘額與或有券源。"""
        clean_codes = [c.strip().upper() for c in (codes or []) if c.strip()]
        with self._connect() as con:
            if clean_codes:
                placeholders = ",".join("?" for _ in clean_codes)
                cur = con.execute(
                    f"""
                    WITH all_codes AS (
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
                    ORDER BY ac.code ASC
                    """,  # noqa: S608
                    [*clean_codes, *clean_codes],
                )
            else:
                cur = con.execute(
                    """
                    WITH all_codes AS (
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
                    ORDER BY ac.code ASC
                    """
                )
            return self._rows_to_dicts(cur)

    # ---------------- Tab 8: SQL Studio ----------------
    def get_sql_presets_and_schema(self) -> dict[str, Any]:
        """回傳 10 組無勝率 SQL Presets 及可用 Tables / Views 結構。"""
        with self._connect() as con:
            tables: list[dict[str, Any]] = []
            for name in _SQLITE_TABLES:
                cols = con.execute(f"DESCRIBE {name}").fetchall()
                tables.append(
                    {
                        "name": name,
                        "columns": [{"name": str(c[0]), "type": str(c[1])} for c in cols],
                    }
                )
            views: list[dict[str, Any]] = []
            for vname in _ANALYTICS_VIEWS:
                cols = con.execute(f"DESCRIBE {vname}").fetchall()
                views.append(
                    {
                        "name": vname,
                        "columns": [{"name": str(c[0]), "type": str(c[1])} for c in cols],
                    }
                )

        return {
            "duckdb_version": DUCKDB_VERSION,
            "presets": [{"id": pid, "title": title, "sql": sql} for pid, (title, sql) in SQL_PRESETS.items()],
            "tables": tables,
            "views": views,
        }

    def run_custom_sql(self, sql: str, *, limit: int = 500) -> dict[str, Any]:
        """執行唯讀 DuckDB SQL 查詢並回傳欄位、資料列、筆數與耗時毫秒。"""
        validated = _validate_readonly_sql(sql)
        safe_limit = max(1, min(limit, 2000))
        t0 = time.perf_counter()
        with self._connect() as con:
            cur = con.execute(validated)
            if not cur.description:
                elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                return {
                    "columns": [],
                    "rows": [],
                    "row_count": 0,
                    "truncated": False,
                    "elapsed_ms": elapsed_ms,
                }
            cols = [str(d[0]) for d in cur.description]
            fetched = cur.fetchmany(safe_limit + 1)
            truncated = len(fetched) > safe_limit
            trimmed = fetched[:safe_limit]
            rows = [[_json_safe(v) for v in row] for row in trimmed]
        elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
        return {
            "columns": cols,
            "rows": rows,
            "row_count": len(rows),
            "truncated": truncated,
            "elapsed_ms": elapsed_ms,
        }
