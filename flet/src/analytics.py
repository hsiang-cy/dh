"""DuckDB 2.0+ 資料分析引擎：直接以 READ_ONLY 模式掛載 SQLite 快取，提供高效 SQL 分析與視覺化統計（全面不含勝率）。"""

from __future__ import annotations

from contextlib import contextmanager
from pathlib import Path
from typing import TYPE_CHECKING, Any, TypedDict

import duckdb

from storage import DEFAULT_DB_PATH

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
        """建立禁止寫入類 SQL 關鍵字錯誤。"""
        return cls(f"僅允許唯讀查詢（禁止 {keyword}）")


class OverviewKpis(TypedDict):
    """總覽 KPI 統計資料（不含勝率）。"""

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


# 內建 10 組 DuckDB 2.0+ SQL 分析範本（全面不含勝率）
SQL_PRESETS: dict[str, tuple[str, str]] = {
    "monthly_pnl": (
        "月度已實現損益與累計走勢",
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
        "各標的已實現損益與持有天數排行",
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
        "已實現交易：持有天數區間損益分布",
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
        "目前持股：零股/定期定額 vs 整張成本比較",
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
        "持股與自選股監理/籌碼風險雷達",
        """SELECT
    code AS 代碼,
    name AS 名稱,
    tracked_from AS 追蹤來源,
    punish_status AS 處置狀態,
    punish_end_date AS 處置迄日,
    notice_status AS 注意狀態,
    margin_unit AS 融資剩餘張,
    short_unit AS 融券剩餘張,
    short_stock_source AS 或有券源
FROM v_portfolio_risk_radar;""",
    ),
    "industry_structure": (
        "加權指數 32 產業點數貢獻與廣度",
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
        "1 分 K 棒重採樣（15 分 K + 均價）",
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
        "全市場日行情高成交額與振幅排行",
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
        "資產淨值與現金/持股水位走勢",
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

_FORBIDDEN_SQL_PREFIXES = ("INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE", "ATTACH", "DETACH", "COPY")

_SQLITE_TABLES: tuple[str, ...] = (
    "profit_loss",
    "profit_loss_details",
    "profit_loss_summaries",
    "positions",
    "position_details",
    "contracts",
    "contract_catalog",
    "settlements",
    "trading_limits_snapshots",
    "account_snapshots",
    "watchlists",
    "watchlist_items",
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

_CORE_VIEWS_SQL: tuple[str, ...] = (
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
    )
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
        100.0 * pl.pnl / NULLIF(COALESCE(d.detail_cost, (pl.quantity * pl.price) - pl.pnl), 0) AS return_pct,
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
    """,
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
    )
    SELECT
        p.code,
        COALESCE(cc.name, c.name, p.code) AS name,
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
        COALESCE(cc.day_trade, '') AS day_trade,
        COALESCE(ap.punish_interval, '') AS punish_interval,
        COALESCE(ap.punish_end_date, '') AS punish_end_date,
        COALESCE(ln.notice_date, '') AS notice_date,
        ms.close AS snap_close,
        ms.change_rate AS snap_change_rate,
        ce.margin_unit,
        ce.short_unit,
        ss.short_stock_source,
        ic.reference_weight_ppm AS idx_weight_ppm
    FROM positions p
    LEFT JOIN contracts c ON c.code = p.code
    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = p.code
    LEFT JOIN pd_agg a ON a.code = p.code
    LEFT JOIN active_punish ap ON ap.code = p.code
    LEFT JOIN latest_notice ln ON ln.code = p.code
    LEFT JOIN market_snapshots ms ON ms.region = 'TW' AND ms.security_type = 'STK' AND ms.code = p.code
    LEFT JOIN credit_enquires ce ON ce.code = p.code
    LEFT JOIN short_stock_sources ss ON ss.code = p.code
    LEFT JOIN index_components_snapshot ic ON ic.index_code = 'IX0001' AND ic.code = p.code
    """,
    """
    CREATE TEMP VIEW v_portfolio_risk_radar AS
    WITH tracked AS (
        SELECT code, '持股' AS src FROM positions
        UNION
        SELECT code, '自選' AS src FROM watchlist_items WHERE region = 'TW' AND security_type = 'STK'
    )
    SELECT
        t.code,
        COALESCE(cc.name, c.name, t.code) AS name,
        STRING_AGG(DISTINCT t.src, '+') AS tracked_from,
        CASE WHEN p.code IS NOT NULL THEN '處置(' || p.interval || ')' ELSE '' END AS punish_status,
        COALESCE(p.end_date, '') AS punish_end_date,
        CASE WHEN n.code IS NOT NULL THEN '注意(' || n.announced_date || ')' ELSE '' END AS notice_status,
        COALESCE(cc.trading_suspended, 0) AS trading_suspended,
        ce.margin_unit,
        ce.short_unit,
        ce.margin_loan_ratio,
        ss.short_stock_source
    FROM tracked t
    LEFT JOIN contracts c ON c.code = t.code
    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = t.code
    LEFT JOIN regulatory_punish p ON p.code = t.code AND p.end_date >= strftime(current_date, '%Y-%m-%d')
    LEFT JOIN (
        SELECT code, MAX(announced_date) AS announced_date FROM regulatory_notice GROUP BY code
    ) n ON n.code = t.code
    LEFT JOIN credit_enquires ce ON ce.code = t.code
    LEFT JOIN short_stock_sources ss ON ss.code = t.code
    GROUP BY 1, 2, 4, 5, 6, 7, 8, 9, 10, 11
    ORDER BY (CASE WHEN punish_status <> '' THEN 0 WHEN notice_status <> '' THEN 1 ELSE 2 END), t.code
    """,
    """
    CREATE TEMP VIEW v_daily_market_breadth AS
    SELECT
        trade_date,
        COUNT(*) AS stock_count,
        SUM(amount) AS total_amount,
        SUM(volume) AS total_volume,
        COUNT(*) FILTER (WHERE close > open) AS red_count,
        COUNT(*) FILTER (WHERE close < open) AS green_count,
        COUNT(*) FILTER (WHERE close = open) AS flat_count,
        ROUND(AVG(100.0 * (high - low) / NULLIF(open, 0)), 2) AS avg_amplitude_pct
    FROM daily_quotes
    GROUP BY trade_date
    ORDER BY trade_date DESC
    """,
)

_KBAR_BUCKET_MAP: dict[str, str] = {
    "1m": "INTERVAL '1 minute'",
    "5m": "INTERVAL '5 minutes'",
    "15m": "INTERVAL '15 minutes'",
    "60m": "INTERVAL '60 minutes'",
    "1D": "INTERVAL '1 day'",
}


class AnalyticsEngine:
    """基於 DuckDB 2.0+ 的唯讀分析查詢引擎（直連 SQLite，UI 無關，全面不含勝率）。"""

    def __init__(self, db_path: Path | str = DEFAULT_DB_PATH) -> None:
        """初始化唯讀 DuckDB 分析引擎與目標 SQLite 路徑。"""
        self.db_path = Path(db_path)

    @contextmanager
    def _connect(self) -> Generator[duckdb.DuckDBPyConnection]:
        con = duckdb.connect(database=":memory:")
        try:
            safe_path = str(self.db_path).replace("'", "''")
            con.execute(f"ATTACH '{safe_path}' AS sdb (TYPE sqlite, READ_ONLY)")
            for tbl in _SQLITE_TABLES:
                # tbl 皆來自模組內部固定常數 _SQLITE_TABLES
                con.execute(f"CREATE TEMP VIEW {tbl} AS SELECT * FROM sdb.{tbl}")  # noqa: S608
            for view_sql in _CORE_VIEWS_SQL:
                con.execute(view_sql)
            yield con
        finally:
            con.close()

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
        cols = [str(d[0]) for d in cursor.description]
        return [dict(zip(cols, row, strict=True)) for row in cursor.fetchall()]

    # ---------------- 總覽、已實現與持股 ----------------
    def get_overview_kpis(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> OverviewKpis:
        """計算總覽頁所需之已實現與目前持股 KPI 指標（不含勝率）。"""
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

        r_vals = r if r is not None else (0, 0, 0.0, 0.0, 0.0, 0, 0, 0.0, 0.0, None, None, 0.0, 0.0, None)
        p_vals = p if p is not None else (0, 0.0, 0.0, 0.0, 0.0, 0.0)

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
        }

    def get_monthly_pnl(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        """依月份統計已實現損益與累計損益走勢（不含勝率）。"""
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
                        SUM(pnl) AS pnl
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
                    SUM(pnl) OVER (ORDER BY month) AS cum_pnl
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
        """依標的彙總已實現損益、報酬率、平均持有天數與稅費排行（不含勝率）。"""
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

    def get_realized_trades(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
        sort_by: str = "date_desc",
    ) -> list[dict[str, Any]]:
        """查詢符合篩選與排序條件的已實現交易紀錄。"""
        where_sql, params = self._build_realized_where(start_date, end_date, keyword, pnl_filter)
        order_map = {
            "date_desc": "date DESC, id DESC",
            "date_asc": "date ASC, id ASC",
            "pnl_desc": "pnl DESC, date DESC",
            "pnl_asc": "pnl ASC, date DESC",
            "ratio_desc": "pr_ratio DESC, date DESC",
            "ratio_asc": "pr_ratio ASC, date DESC",
        }
        order_sql = order_map.get(sort_by, "date DESC, id DESC")
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT *
                FROM v_realized_trades
                {where_sql}
                ORDER BY {order_sql}
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_realized_trade_details(self, pl_id: int) -> list[dict[str, Any]]:
        """查詢單筆已實現交易對應的買入明細。"""
        return self.get_realized_trade_details_batch([pl_id]).get(pl_id, [])

    def get_realized_trade_details_batch(self, pl_ids: list[int]) -> dict[int, list[dict[str, Any]]]:
        """批次查詢多筆已實現交易對應的買入明細。"""
        if not pl_ids:
            return {}
        placeholders = ",".join("?" for _ in pl_ids)
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
                    pl_id, buy_date, code, quantity, buy_price, cost, fee, tax,
                    ex_dividend_amt, interest, dseq, trade_type, cond
                FROM profit_loss_details
                WHERE pl_id IN ({placeholders})
                ORDER BY pl_id ASC, buy_date ASC, id ASC
                """,  # noqa: S608
                pl_ids,
            )
            rows = self._rows_to_dicts(cur)
        grouped: dict[int, list[dict[str, Any]]] = {}
        for r in rows:
            grouped.setdefault(int(r["pl_id"]), []).append(r)
        return grouped

    def get_profit_loss_summaries(self, keyword: str = "") -> list[dict[str, Any]]:
        """查詢官方已實現損益彙總表（profit_loss_summaries）供對帳使用。"""
        kw = keyword.strip()
        where_sql = ""
        params: list[Any] = []
        if kw:
            where_sql = "WHERE LOWER(s.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, s.code)) LIKE LOWER(?)"
            like = f"%{kw}%"
            params = [like, like]
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
                    s.begin_date,
                    s.end_date,
                    s.code,
                    COALESCE(c.name, s.code) AS name,
                    s.cond,
                    s.quantity,
                    s.entry_price,
                    s.cover_price,
                    s.buy_cost,
                    s.sell_cost,
                    s.pnl,
                    s.pnl_pct
                FROM profit_loss_summaries s
                LEFT JOIN contracts c ON c.code = s.code
                {where_sql}
                ORDER BY s.end_date DESC, s.pnl DESC
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_positions_with_details(self, keyword: str = "") -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        """查詢目前持股（含監理/當沖/籌碼擴充欄位與逐筆買入明細）與近期交割款。"""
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
                    fee, ex_dividends, interest, dseq, cond
                FROM position_details
                ORDER BY code ASC, buy_date DESC, id DESC
                """
            )
            details = self._rows_to_dicts(d_cur)

            s_cur = con.execute("SELECT t_day, date, amount FROM settlements ORDER BY t_day ASC")
            settlements = self._rows_to_dicts(s_cur)

        by_code: dict[str, list[dict[str, Any]]] = {}
        for d in details:
            by_code.setdefault(str(d["code"]), []).append(d)
        for p in positions:
            p["lots"] = by_code.get(str(p["code"]), [])

        return positions, settlements

    def get_dca_vs_lot_comparison(self, keyword: str = "") -> list[dict[str, Any]]:
        """比較目前持股中「零股/定期定額」與「整張」之平均成本與含息報酬率。"""
        kw = keyword.strip()
        where_sql = ""
        params: list[Any] = []
        if kw:
            where_sql = "WHERE LOWER(pd.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, pd.code)) LIKE LOWER(?)"
            like = f"%{kw}%"
            params = [like, like]
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
                    pd.code,
                    COALESCE(c.name, pd.code) AS name,
                    CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS lot_type,
                    COUNT(*) AS buy_count,
                    SUM(pd.quantity) AS shares,
                    SUM(pd.cost) AS total_cost,
                    SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0) AS avg_cost,
                    SUM(pd.pnl) AS unrealized_pnl,
                    SUM(pd.ex_dividends) AS ex_dividends,
                    SUM(pd.pnl + pd.ex_dividends) AS pnl_with_div,
                    100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0) AS return_with_div_pct
                FROM position_details pd
                LEFT JOIN contracts c ON c.code = pd.code
                {where_sql}
                GROUP BY 1, 2, 3
                ORDER BY pd.code, lot_type
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_latest_trading_limits(self) -> dict[str, Any] | None:
        """取得最新一筆電子與資券交易額度快照。"""
        with self._connect() as con:
            cur = con.execute("SELECT * FROM trading_limits_snapshots ORDER BY snapshot_date DESC LIMIT 1")
            rows = self._rows_to_dicts(cur)
        return rows[0] if rows else None

    def get_portfolio_risk_radar(self) -> list[dict[str, Any]]:
        """查詢持股與自選股之處置／注意／資券籌碼風險雷達。"""
        with self._connect() as con:
            cur = con.execute("SELECT * FROM v_portfolio_risk_radar")
            return self._rows_to_dicts(cur)

    # ---------------- 自選股與個股健檢 ----------------
    def get_watchlist_quotes(self, watchlist_id: int) -> list[dict[str, Any]]:
        """查詢指定自選股群組的最新快照、名稱與監理狀態。"""
        with self._connect() as con:
            cur = con.execute(
                """
                WITH active_punish AS (
                    SELECT code, MAX(interval) AS punish_interval
                    FROM regulatory_punish
                    WHERE end_date >= strftime(current_date, '%Y-%m-%d')
                    GROUP BY code
                ),
                latest_notice AS (
                    SELECT code, MAX(announced_date) AS notice_date
                    FROM regulatory_notice
                    GROUP BY code
                )
                SELECT
                    w.region,
                    w.security_type,
                    w.code,
                    w.note,
                    COALESCE(cc.name, c.name, w.note, w.code) AS name,
                    COALESCE(ms.exchange, cc.exchange, '') AS exchange,
                    ms.close,
                    ms.open,
                    ms.high,
                    ms.low,
                    ms.change_price,
                    ms.change_rate,
                    ms.total_volume,
                    ms.total_amount,
                    ms.buy_price,
                    ms.buy_volume,
                    ms.sell_price,
                    ms.sell_volume,
                    ms.session,
                    ms.ext_close,
                    ms.updated_at,
                    COALESCE(ap.punish_interval, '') AS punish_interval,
                    COALESCE(ln.notice_date, '') AS notice_date
                FROM watchlist_items w
                LEFT JOIN contract_catalog cc
                    ON cc.region = w.region AND cc.security_type = w.security_type AND cc.code = w.code
                LEFT JOIN contracts c ON w.region = 'TW' AND c.code = w.code
                LEFT JOIN market_snapshots ms
                    ON ms.region = w.region AND ms.security_type = w.security_type AND ms.code = w.code
                LEFT JOIN active_punish ap ON w.region = 'TW' AND ap.code = w.code
                LEFT JOIN latest_notice ln ON w.region = 'TW' AND ln.code = w.code
                WHERE w.watchlist_id = ?
                ORDER BY w.sort_order ASC, w.added_at ASC
                """,
                [watchlist_id],
            )
            return self._rows_to_dicts(cur)

    def get_contract_inspector(
        self,
        code: str,
        *,
        region: str = "TW",
        security_type: str = "STK",
    ) -> dict[str, Any]:
        """彙整單一標的之商品規格、最新快照、資券餘額、或有券源與處置/注意紀錄。"""
        norm_code = code.strip().upper()
        reg = region.upper()
        st = security_type.upper()
        with self._connect() as con:
            cat = self._rows_to_dicts(
                con.execute(
                    "SELECT * FROM contract_catalog WHERE region = ? AND security_type = ? AND code = ?",
                    [reg, st, norm_code],
                )
            )
            snap = self._rows_to_dicts(
                con.execute(
                    "SELECT * FROM market_snapshots WHERE region = ? AND security_type = ? AND code = ?",
                    [reg, st, norm_code],
                )
            )
            credit = (
                self._rows_to_dicts(con.execute("SELECT * FROM credit_enquires WHERE code = ?", [norm_code]))
                if reg == "TW"
                else []
            )
            short = (
                self._rows_to_dicts(con.execute("SELECT * FROM short_stock_sources WHERE code = ?", [norm_code]))
                if reg == "TW"
                else []
            )
            punish = (
                self._rows_to_dicts(
                    con.execute("SELECT * FROM regulatory_punish WHERE code = ? ORDER BY end_date DESC", [norm_code])
                )
                if reg == "TW"
                else []
            )
            notice = (
                self._rows_to_dicts(
                    con.execute(
                        "SELECT * FROM regulatory_notice WHERE code = ? ORDER BY announced_date DESC", [norm_code]
                    )
                )
                if reg == "TW"
                else []
            )
        return {
            "code": norm_code,
            "region": reg,
            "security_type": st,
            "catalog": cat[0] if cat else None,
            "snapshot": snap[0] if snap else None,
            "credit": credit[0] if credit else None,
            "short_source": short[0] if short else None,
            "punish": punish,
            "notice": notice,
        }

    def get_resampled_kbars(
        self,
        code: str,
        *,
        region: str = "TW",
        interval: str = "15m",
        limit: int = 120,
    ) -> list[dict[str, Any]]:
        """以 DuckDB time_bucket 將 1 分 K 棒重採樣為 1m/5m/15m/60m/1D 並計算區間 VWAP。"""
        bucket_expr = _KBAR_BUCKET_MAP.get(interval, "INTERVAL '15 minutes'")
        norm_code = code.strip().upper()
        reg = region.upper()
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
                    strftime(
                        time_bucket(
                            {bucket_expr},
                            TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))
                        ),
                        '%Y-%m-%d %H:%M'
                    ) AS bar_time,
                    arg_min(open, ts) AS open,
                    MAX(high) AS high,
                    MIN(low) AS low,
                    arg_max(close, ts) AS close,
                    SUM(volume) AS volume,
                    SUM(amount) AS amount,
                    CASE
                        WHEN ? = 'TW' THEN ROUND(SUM(amount) / NULLIF(SUM(volume) * 1000.0, 0), 2)
                        ELSE ROUND(SUM(amount) / NULLIF(SUM(volume), 0), 2)
                    END AS vwap
                FROM kbars
                WHERE region = ? AND code = ?
                GROUP BY 1
                ORDER BY 1 DESC
                LIMIT ?
                """,  # noqa: S608
                [reg, reg, norm_code, limit],
            )
            return self._rows_to_dicts(cur)

    # ---------------- 大盤結構、排行榜、全市場與風控監理 ----------------
    def get_index_structure(self, index_code: str = "IX0001") -> dict[str, Any]:
        """取得大盤 32 產業類股結構與前 25 大正/負點數貢獻成分股。"""
        with self._connect() as con:
            groups = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT *
                    FROM index_industry_groups
                    WHERE index_code = ?
                    ORDER BY points DESC
                    """,
                    [index_code],
                )
            )
            top_pos = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT
                        ic.*,
                        COALESCE(cc.name, c.name, ic.code) AS name
                    FROM index_components_snapshot ic
                    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ic.code
                    LEFT JOIN contracts c ON c.code = ic.code
                    WHERE ic.index_code = ?
                    ORDER BY ic.points DESC
                    LIMIT 25
                    """,
                    [index_code],
                )
            )
            top_neg = self._rows_to_dicts(
                con.execute(
                    """
                    SELECT
                        ic.*,
                        COALESCE(cc.name, c.name, ic.code) AS name
                    FROM index_components_snapshot ic
                    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ic.code
                    LEFT JOIN contracts c ON c.code = ic.code
                    WHERE ic.index_code = ?
                    ORDER BY ic.points ASC
                    LIMIT 25
                    """,
                    [index_code],
                )
            )
        return {"index_code": index_code, "groups": groups, "top_positive": top_pos, "top_negative": top_neg}

    def get_scanner_rankings(self, scanner_type: str) -> list[dict[str, Any]]:
        """讀取指定排行榜類型之最新交易日排行快照。"""
        with self._connect() as con:
            cur = con.execute(
                """
                WITH latest AS (
                    SELECT MAX(trade_date) AS d
                    FROM scanner_snapshots
                    WHERE scanner_type = ?
                )
                SELECT s.*
                FROM scanner_snapshots s
                JOIN latest l ON l.d = s.trade_date
                WHERE s.scanner_type = ?
                ORDER BY s.rank_pos ASC
                """,
                [scanner_type, scanner_type],
            )
            return self._rows_to_dicts(cur)

    def get_daily_quotes_screen(
        self,
        *,
        keyword: str = "",
        min_amount_m: float = 0.0,
        sort_by: str = "amount_desc",
        limit: int = 100,
    ) -> list[dict[str, Any]]:
        """依成交額、振幅或漲跌篩選最新交易日全市場日行情（daily_quotes）。"""
        order_map = {
            "amount_desc": "dq.amount DESC",
            "volume_desc": "dq.volume DESC",
            "amplitude_desc": "amplitude_pct DESC",
            "change_desc": "intraday_chg_pct DESC",
            "change_asc": "intraday_chg_pct ASC",
        }
        order_sql = order_map.get(sort_by, "dq.amount DESC")
        clauses = ["dq.amount >= ?"]
        params: list[Any] = [int(min_amount_m * 1_000_000)]
        kw = keyword.strip()
        if kw:
            clauses.append("(LOWER(dq.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, dq.code)) LIKE LOWER(?))")
            like = f"%{kw}%"
            params.extend([like, like])
        where_sql = "WHERE " + " AND ".join(clauses)
        params.append(limit)
        with self._connect() as con:
            cur = con.execute(
                f"""
                WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)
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
                    ROUND(100.0 * (dq.close - dq.open) / NULLIF(dq.open, 0), 2) AS intraday_chg_pct
                FROM daily_quotes dq
                JOIN latest l ON l.d = dq.trade_date
                LEFT JOIN contracts c ON c.code = dq.code
                LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = dq.code
                {where_sql}
                ORDER BY {order_sql}
                LIMIT ?
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_daily_market_breadth(self, limit: int = 10) -> list[dict[str, Any]]:
        """查詢全市場每日漲跌家數、總成交額與平均振幅。"""
        with self._connect() as con:
            cur = con.execute("SELECT * FROM v_daily_market_breadth LIMIT ?", [limit])
            return self._rows_to_dicts(cur)

    def get_regulatory_lists(self, keyword: str = "") -> dict[str, list[dict[str, Any]]]:
        """查詢全市場現行處置股與注意股，並標記是否為使用者持股或自選股。"""
        kw = keyword.strip()
        like = f"%{kw}%"
        with self._connect() as con:
            p_where = (
                "WHERE (LOWER(p.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, p.code)) LIKE LOWER(?))" if kw else ""
            )
            p_params = [like, like] if kw else []
            punish = self._rows_to_dicts(
                con.execute(
                    f"""
                    WITH tracked AS (
                        SELECT code, '持股' AS src FROM positions
                        UNION
                        SELECT code, '自選' AS src FROM watchlist_items WHERE region = 'TW'
                    ),
                    t_agg AS (
                        SELECT code, STRING_AGG(DISTINCT src, '+') AS tracked_from FROM tracked GROUP BY code
                    )
                    SELECT
                        p.*,
                        COALESCE(cc.name, c.name, p.code) AS name,
                        COALESCE(t.tracked_from, '') AS tracked_from
                    FROM regulatory_punish p
                    LEFT JOIN contracts c ON c.code = p.code
                    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = p.code
                    LEFT JOIN t_agg t ON t.code = p.code
                    {p_where}
                    ORDER BY (CASE WHEN t.tracked_from IS NOT NULL THEN 0 ELSE 1 END), p.end_date DESC, p.code
                    """,  # noqa: S608
                    p_params,
                )
            )
            n_where = (
                "WHERE (LOWER(n.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, n.code)) LIKE LOWER(?))" if kw else ""
            )
            n_params = [like, like] if kw else []
            notice = self._rows_to_dicts(
                con.execute(
                    f"""
                    WITH tracked AS (
                        SELECT code, '持股' AS src FROM positions
                        UNION
                        SELECT code, '自選' AS src FROM watchlist_items WHERE region = 'TW'
                    ),
                    t_agg AS (
                        SELECT code, STRING_AGG(DISTINCT src, '+') AS tracked_from FROM tracked GROUP BY code
                    )
                    SELECT
                        n.*,
                        COALESCE(cc.name, c.name, n.code) AS name,
                        COALESCE(t.tracked_from, '') AS tracked_from
                    FROM regulatory_notice n
                    LEFT JOIN contracts c ON c.code = n.code
                    LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = n.code
                    LEFT JOIN t_agg t ON t.code = n.code
                    {n_where}
                    ORDER BY (CASE WHEN t.tracked_from IS NOT NULL THEN 0 ELSE 1 END), n.announced_date DESC, n.code
                    """,  # noqa: S608
                    n_params,
                )
            )
        return {"punish": punish, "notice": notice}

    def get_credit_and_short_list(self, keyword: str = "") -> list[dict[str, Any]]:
        """查詢已快取之資券餘額與或有券源清單。"""
        kw = keyword.strip()
        where_sql = ""
        params: list[Any] = []
        if kw:
            where_sql = "WHERE LOWER(ce.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, ce.code)) LIKE LOWER(?)"
            like = f"%{kw}%"
            params = [like, like]
        with self._connect() as con:
            cur = con.execute(
                f"""
                SELECT
                    ce.code,
                    COALESCE(cc.name, c.name, ce.code) AS name,
                    ce.update_time,
                    ce.margin_unit,
                    ce.short_unit,
                    ce.margin_loan_ratio,
                    ce.short_margin_ratio,
                    ss.short_stock_source,
                    ce.synced_at
                FROM credit_enquires ce
                LEFT JOIN short_stock_sources ss ON ss.code = ce.code
                LEFT JOIN contracts c ON c.code = ce.code
                LEFT JOIN contract_catalog cc ON cc.region = 'TW' AND cc.security_type = 'STK' AND cc.code = ce.code
                {where_sql}
                ORDER BY ce.code ASC
                """,  # noqa: S608
                params,
            )
            return self._rows_to_dicts(cur)

    def get_recent_stream_signals(self, limit: int = 100) -> list[dict[str, Any]]:
        """讀取近期落盤的即時異動訊號紀錄。"""
        with self._connect() as con:
            cur = con.execute("SELECT * FROM stream_signals_log ORDER BY id DESC LIMIT ?", [limit])
            return self._rows_to_dicts(cur)

    def get_schema_catalog(self) -> list[dict[str, Any]]:
        """列出 SQL 工作台可用之所有資料表與分析視圖。"""
        views = ["v_realized_trades", "v_positions_enriched", "v_portfolio_risk_radar", "v_daily_market_breadth"]
        catalog: list[dict[str, Any]] = [{"name": v, "kind": "VIEW"} for v in views]
        catalog.extend({"name": t, "kind": "TABLE"} for t in _SQLITE_TABLES)
        return catalog

    def run_custom_sql(self, sql: str, limit: int = 500) -> tuple[list[str], list[tuple[Any, ...]]]:
        """執行唯讀 DuckDB SQL 查詢，回傳 (columns, rows)。"""
        cleaned = (sql or "").strip()
        if not cleaned:
            raise ReadOnlySqlError.empty()
        first_token = cleaned.lstrip("(").split(None, 1)[0].upper()
        if first_token in _FORBIDDEN_SQL_PREFIXES:
            raise ReadOnlySqlError.forbidden(first_token)
        with self._connect() as con:
            cur = con.execute(cleaned)
            if not cur.description:
                return [], []
            cols = [str(d[0]) for d in cur.description]
            rows = cur.fetchmany(limit)
            return cols, rows
