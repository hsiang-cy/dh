"""DuckDB 2.0+ 資料分析引擎：直接以 READ_ONLY 模式掛載 SQLite 快取，提供高效 SQL 分析與視覺化統計。"""

from __future__ import annotations

from contextlib import contextmanager
from pathlib import Path
from typing import Any, Iterator

import duckdb

from storage import DEFAULT_DB_PATH

DUCKDB_VERSION = duckdb.__version__

# 內建 DuckDB SQL 分析範本（使用者可直接執行或修改）
SQL_PRESETS: dict[str, tuple[str, str]] = {
    "monthly": (
        "月度損益與累計走勢",
        """SELECT
    strftime(CAST(date AS DATE), '%Y-%m') AS 月份,
    COUNT(*) AS 筆數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(sell_amount), 0) AS 賣出金額,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(SUM(SUM(pnl)) OVER (ORDER BY strftime(CAST(date AS DATE), '%Y-%m')), 0) AS 累計損益,
    ROUND(100.0 * COUNT(*) FILTER (WHERE pnl > 0) / COUNT(*), 1) AS 勝率百分比
FROM v_realized_trades
GROUP BY 1
ORDER BY 1 DESC;""",
    ),
    "by_symbol": (
        "各標的損益與持有天數排行",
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
    ROUND(SUM(pd.pnl + pd.ex_dividends), 0) AS 含息損益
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
    "holding_buckets": (
        "已實現交易：持有天數區間與勝率",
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
    ROUND(100.0 * COUNT(*) FILTER (WHERE pnl > 0) / COUNT(*), 1) AS 勝率百分比,
    ROUND(SUM(pnl), 0) AS 總損益,
    ROUND(AVG(pnl), 0) AS 平均單筆損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 總損益 DESC;""",
    ),
}

_FORBIDDEN_SQL_PREFIXES = ("INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE", "ATTACH", "DETACH", "COPY")


class AnalyticsEngine:
    """基於 DuckDB 2.0+ 的唯讀分析查詢引擎（直連 SQLite）。"""

    def __init__(self, db_path: Path | str = DEFAULT_DB_PATH):
        self.db_path = Path(db_path)

    @contextmanager
    def _connect(self) -> Iterator[duckdb.DuckDBPyConnection]:
        con = duckdb.connect(database=":memory:")
        try:
            safe_path = str(self.db_path).replace("'", "''")
            con.execute(f"ATTACH '{safe_path}' AS sdb (TYPE sqlite, READ_ONLY)")
            con.execute("CREATE TEMP VIEW profit_loss AS SELECT * FROM sdb.profit_loss")
            con.execute("CREATE TEMP VIEW profit_loss_details AS SELECT * FROM sdb.profit_loss_details")
            con.execute("CREATE TEMP VIEW positions AS SELECT * FROM sdb.positions")
            con.execute("CREATE TEMP VIEW position_details AS SELECT * FROM sdb.position_details")
            con.execute("CREATE TEMP VIEW contracts AS SELECT * FROM sdb.contracts")
            con.execute("CREATE TEMP VIEW settlements AS SELECT * FROM sdb.settlements")
            con.execute("CREATE TEMP VIEW account_snapshots AS SELECT * FROM sdb.account_snapshots")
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
                """
            )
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
        cols = [d[0] for d in cursor.description]
        return [dict(zip(cols, row)) for row in cursor.fetchall()]

    def get_overview_kpis(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> dict[str, Any]:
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
                """,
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

        trade_count = int(r[0] or 0)
        win_count = int(r[5] or 0)
        total_cost = float(r[3] or 0.0)
        total_pnl = float(r[2] or 0.0)
        gross_profit = float(r[7] or 0.0)
        gross_loss = float(r[8] or 0.0)

        return {
            "trade_count": trade_count,
            "symbol_count": int(r[1] or 0),
            "total_pnl": total_pnl,
            "total_cost": total_cost,
            "total_sell_amount": float(r[4] or 0.0),
            "total_return_pct": (100.0 * total_pnl / total_cost) if total_cost else 0.0,
            "win_count": win_count,
            "loss_count": int(r[6] or 0),
            "win_rate": (100.0 * win_count / trade_count) if trade_count else 0.0,
            "gross_profit": gross_profit,
            "gross_loss": gross_loss,
            "profit_factor": (gross_profit / gross_loss) if gross_loss > 0 else None,
            "avg_win": float(r[9]) if r[9] is not None else 0.0,
            "avg_loss": float(r[10]) if r[10] is not None else 0.0,
            "total_fee": float(r[11] or 0.0),
            "total_tax": float(r[12] or 0.0),
            "avg_holding_days": float(r[13]) if r[13] is not None else None,
            "pos_count": int(p[0] or 0),
            "pos_cost": float(p[1] or 0.0),
            "pos_mv": float(p[2] or 0.0),
            "pos_pnl": float(p[3] or 0.0),
            "pos_ex_div": float(p[4] or 0.0),
            "pos_fee": float(p[5] or 0.0),
        }

    def get_monthly_pnl(
        self,
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        where_sql, params = self._build_realized_where(start_date, end_date, keyword, pnl_filter)
        with self._connect() as con:
            cur = con.execute(
                f"""
                WITH m AS (
                    SELECT
                        strftime(CAST(date AS DATE), '%Y-%m') AS month,
                        COUNT(*) AS trades,
                        SUM(quantity) AS shares,
                        SUM(sell_amount) AS sell_amount,
                        SUM(pnl) AS pnl,
                        100.0 * COUNT(*) FILTER (WHERE pnl > 0) / COUNT(*) AS win_rate
                    FROM v_realized_trades
                    {where_sql}
                    GROUP BY 1
                )
                SELECT
                    month,
                    trades,
                    shares,
                    sell_amount,
                    pnl,
                    SUM(pnl) OVER (ORDER BY month) AS cum_pnl,
                    win_rate
                FROM m
                ORDER BY month DESC
                """,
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
                    100.0 * COUNT(*) FILTER (WHERE pnl > 0) / COUNT(*) AS win_rate,
                    AVG(holding_days) AS avg_holding_days,
                    SUM(total_fee + total_tax) AS fees_and_tax
                FROM v_realized_trades
                {where_sql}
                GROUP BY code, name
                ORDER BY pnl DESC
                """,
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
                """,
                params,
            )
            return self._rows_to_dicts(cur)

    def get_realized_trade_details(self, pl_id: int) -> list[dict[str, Any]]:
        return self.get_realized_trade_details_batch([pl_id]).get(pl_id, [])

    def get_realized_trade_details_batch(self, pl_ids: list[int]) -> dict[int, list[dict[str, Any]]]:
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
                """,
                pl_ids,
            )
            rows = self._rows_to_dicts(cur)
        grouped: dict[int, list[dict[str, Any]]] = {}
        for r in rows:
            grouped.setdefault(int(r["pl_id"]), []).append(r)
        return grouped

    def get_positions_with_details(self, keyword: str = "") -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        kw = keyword.strip()
        where_sql = ""
        params: list[Any] = []
        if kw:
            where_sql = "WHERE LOWER(p.code) LIKE LOWER(?) OR LOWER(COALESCE(c.name, p.code)) LIKE LOWER(?)"
            like = f"%{kw}%"
            params = [like, like]

        with self._connect() as con:
            cur = con.execute(
                f"""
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
                )
                SELECT
                    p.code,
                    COALESCE(c.name, p.code) AS name,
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
                        / NULLIF(COALESCE(a.total_cost, p.quantity * p.avg_price), 0) AS return_with_div_pct
                FROM positions p
                LEFT JOIN contracts c ON c.code = p.code
                LEFT JOIN pd_agg a ON a.code = p.code
                {where_sql}
                ORDER BY market_value DESC
                """,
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
            by_code.setdefault(d["code"], []).append(d)
        for p in positions:
            p["lots"] = by_code.get(p["code"], [])

        return positions, settlements

    def run_custom_sql(self, sql: str, limit: int = 500) -> tuple[list[str], list[tuple[Any, ...]]]:
        """執行唯讀 DuckDB SQL 查詢，回傳 (columns, rows)。"""
        cleaned = (sql or "").strip()
        if not cleaned:
            raise ValueError("請輸入 SQL 查詢語句")
        first_token = cleaned.lstrip("(").split(None, 1)[0].upper()
        if first_token in _FORBIDDEN_SQL_PREFIXES:
            raise ValueError(f"僅允許唯讀查詢（禁止 {first_token}）")
        with self._connect() as con:
            cur = con.execute(cleaned)
            if cur.description is None:
                return [], []
            cols = [d[0] for d in cur.description]
            rows = cur.fetchmany(limit)
            return cols, rows
