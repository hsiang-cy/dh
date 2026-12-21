"""SQLite 本地快取儲存層：保存永豐金 Shioaji 歷史交易紀錄、持倉與標的名稱，避免重複呼叫 API。"""

from __future__ import annotations

import datetime as dt
import sqlite3
from pathlib import Path
from typing import Iterable

PROJECT_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_DB_PATH = PROJECT_ROOT / "data" / "dahow.db"

# Shioaji list_profit_loss 單次查詢上限為 12 個月，保守以 360 天切段
MAX_CHUNK_DAYS = 360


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


class Storage:
    """SQLite 本地交易紀錄快取。"""

    def __init__(self, db_path: Path | str = DEFAULT_DB_PATH):
        self.db_path = Path(db_path)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.init_schema()

    def connect(self) -> sqlite3.Connection:
        con = sqlite3.connect(str(self.db_path), timeout=30.0)
        con.row_factory = sqlite3.Row
        con.execute("PRAGMA foreign_keys = ON")
        return con

    def init_schema(self) -> None:
        with self.connect() as con:
            con.executescript(
                """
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
            )

    # ---------------- Meta ----------------
    def set_meta(self, **kwargs: object) -> None:
        with self.connect() as con:
            con.executemany(
                "INSERT INTO meta(key, value) VALUES (?, ?) "
                "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [(k, "" if v is None else str(v)) for k, v in kwargs.items()],
            )

    def get_meta(self) -> dict[str, str]:
        with self.connect() as con:
            rows = con.execute("SELECT key, value FROM meta").fetchall()
            return {r["key"]: r["value"] for r in rows}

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
        """
        計算需要向 Shioaji 抓取的日期區間：
        - 自動扣除 SQLite 已快取的歷史區間（避免重複抓舊資料）
        - 最近 recent_buffer_days 天內會重新整理以確保最新成交入帳
        - 每段自動切分在 360 天以內（符合 Shioaji 12 個月上限）
        """
        start = _parse_date(begin_date)
        end = _parse_date(end_date)
        if start > end:
            raise ValueError("起始日期不可晚於結束日期")

        if force:
            return _split_chunk(start, end)

        today = dt.date.today()
        safe_cutoff = today - dt.timedelta(days=recent_buffer_days)

        with self.connect() as con:
            if require_details:
                rows = con.execute(
                    "SELECT begin_date, end_date FROM sync_ranges WHERE with_details = 1"
                ).fetchall()
            else:
                rows = con.execute("SELECT begin_date, end_date FROM sync_ranges").fetchall()

        covered: list[tuple[dt.date, dt.date]] = []
        for r in rows:
            cs = _parse_date(r["begin_date"])
            ce = min(_parse_date(r["end_date"]), safe_cutoff)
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
        with_details: bool,
    ) -> None:
        now = dt.datetime.now().isoformat(timespec="seconds")
        with self.connect() as con:
            con.execute(
                "INSERT INTO sync_ranges(begin_date, end_date, record_count, with_details, synced_at) "
                "VALUES (?, ?, ?, ?, ?)",
                (begin_date, end_date, record_count, 1 if with_details else 0, now),
            )

    def get_cache_stats(self) -> dict[str, object]:
        with self.connect() as con:
            pl_row = con.execute(
                "SELECT COUNT(*) AS cnt, MIN(date) AS min_d, MAX(date) AS max_d, "
                "SUM(CASE WHEN details_fetched = 1 THEN 1 ELSE 0 END) AS detail_cnt "
                "FROM profit_loss"
            ).fetchone()
            pos_cnt = con.execute("SELECT COUNT(*) FROM positions").fetchone()[0]
            posd_cnt = con.execute("SELECT COUNT(*) FROM position_details").fetchone()[0]
            contract_cnt = con.execute("SELECT COUNT(*) FROM contracts").fetchone()[0]
        meta = self.get_meta()
        return {
            "profit_loss_count": pl_row["cnt"] or 0,
            "profit_loss_detail_count": pl_row["detail_cnt"] or 0,
            "min_date": pl_row["min_d"] or "",
            "max_date": pl_row["max_d"] or "",
            "positions_count": pos_cnt,
            "position_details_count": posd_cnt,
            "contracts_count": contract_cnt,
            "last_sync_at": meta.get("last_sync_at", ""),
            "last_balance": meta.get("last_balance", ""),
            "last_usage_mb": meta.get("last_usage_mb", ""),
            "last_usage_limit_mb": meta.get("last_usage_limit_mb", ""),
            "db_path": str(self.db_path),
        }

    # ---------------- 標的名稱快取 ----------------
    def get_missing_contract_codes(self, codes: Iterable[str]) -> list[str]:
        unique = sorted({c for c in codes if c})
        if not unique:
            return []
        with self.connect() as con:
            placeholders = ",".join("?" for _ in unique)
            existing = {
                r[0]
                for r in con.execute(
                    f"SELECT code FROM contracts WHERE code IN ({placeholders})", unique
                ).fetchall()
            }
        return [c for c in unique if c not in existing]

    def upsert_contracts(self, rows: list[dict[str, object]]) -> None:
        if not rows:
            return
        now = dt.datetime.now().isoformat(timespec="seconds")
        with self.connect() as con:
            con.executemany(
                "INSERT INTO contracts(code, name, exchange, category, reference, updated_at) "
                "VALUES (?, ?, ?, ?, ?, ?) "
                "ON CONFLICT(code) DO UPDATE SET "
                "name = excluded.name, exchange = excluded.exchange, "
                "category = excluded.category, reference = excluded.reference, "
                "updated_at = excluded.updated_at",
                [
                    (
                        r["code"],
                        r["name"],
                        r.get("exchange", ""),
                        r.get("category", ""),
                        r.get("reference"),
                        now,
                    )
                    for r in rows
                ],
            )

    # ---------------- 已實現損益 ----------------
    def upsert_profit_loss_batch(self, items: list[dict[str, object]]) -> list[tuple[int, bool]]:
        """
        寫入或更新一批已實現損益紀錄。
        回傳每筆對應的 (db_row_id, already_has_details)。
        """
        now = dt.datetime.now().isoformat(timespec="seconds")
        results: list[tuple[int, bool]] = []
        with self.connect() as con:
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

    def replace_profit_loss_details(self, pl_id: int, details: list[dict[str, object]]) -> None:
        with self.connect() as con:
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

    # ---------------- 持倉 / 交割 / 帳戶快照 ----------------
    def replace_positions(
        self,
        positions: list[dict[str, object]],
        details: list[dict[str, object]],
    ) -> None:
        now = dt.datetime.now().isoformat(timespec="seconds")
        with self.connect() as con:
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

    def replace_settlements(self, settlements: list[dict[str, object]]) -> None:
        now = dt.datetime.now().isoformat(timespec="seconds")
        with self.connect() as con:
            con.execute("DELETE FROM settlements")
            if settlements:
                con.executemany(
                    "INSERT INTO settlements(t_day, date, amount, updated_at) VALUES (?, ?, ?, ?)",
                    [(s["t_day"], s["date"], s["amount"], now) for s in settlements],
                )

    def upsert_account_snapshot(
        self,
        *,
        acc_balance: float | None,
        total_cost: float,
        total_market_value: float,
        total_unrealized_pnl: float,
        total_ex_dividends: float,
    ) -> None:
        today = dt.date.today().isoformat()
        now = dt.datetime.now().isoformat(timespec="seconds")
        with self.connect() as con:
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
                (
                    today,
                    acc_balance,
                    total_cost,
                    total_market_value,
                    total_unrealized_pnl,
                    total_ex_dividends,
                    now,
                ),
            )

    def clear_all_cache(self) -> None:
        """清除所有快取資料（保留結構），供重新同步使用。"""
        with self.connect() as con:
            con.executescript(
                """
                DELETE FROM profit_loss_details;
                DELETE FROM profit_loss;
                DELETE FROM sync_ranges;
                DELETE FROM positions;
                DELETE FROM position_details;
                DELETE FROM settlements;
                DELETE FROM account_snapshots;
                DELETE FROM meta;
                """
            )
