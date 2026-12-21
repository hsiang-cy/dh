"""FastAPI 請求與回應資料模型（Pydantic v2）。"""

from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field


class SyncJobRequest(BaseModel):
    """啟動增量同步背景作業之請求內容。"""

    begin_date: str = ""
    end_date: str = ""
    fetch_details: bool = True
    force: bool = False
    scopes: list[str] = Field(
        default_factory=lambda: ["realized", "positions", "summary", "trading_limits", "regulatory", "index"]
    )


class SelectiveSyncRequest(BaseModel):
    """單一模組選擇性同步請求。"""

    scope: Literal[
        "accounting",
        "daily_quotes",
        "scanners",
        "credit",
        "punish",
        "notice",
        "index_components",
        "kbars",
        "ticks",
        "snapshots",
        "trading_limits",
        "summary",
    ]
    begin_date: str = ""
    end_date: str = ""
    date: str = ""
    region: str = "TW"
    security_type: str = "STK"
    code: str = ""
    codes: list[str] = Field(default_factory=list)
    index_code: str = "IX0001"
    scanner_type: str = "AmountRank"
    count: int = Field(default=50, ge=1, le=200)
    descending: bool = True


class CacheClearRequest(BaseModel):
    """清除快取請求（必須明確確認）。"""

    confirm: bool = False


class WatchlistCreateRequest(BaseModel):
    """建立自選股群組請求。"""

    name: str = Field(min_length=1, max_length=64)


class WatchlistRenameRequest(BaseModel):
    """重新命名自選股群組請求。"""

    name: str = Field(min_length=1, max_length=64)


class WatchlistItemCreateRequest(BaseModel):
    """新增自選股項目請求。"""

    code: str = Field(min_length=1, max_length=24)
    region: str = Field(default="TW", min_length=2, max_length=8)
    security_type: str = Field(default="STK", min_length=2, max_length=8)
    note: str = Field(default="", max_length=200)


class SnapshotTarget(BaseModel):
    """單一市場快照查詢目標。"""

    region: str = "TW"
    security_type: str = "STK"
    code: str


class SnapshotRefreshRequest(BaseModel):
    """批次更新市場快照請求。"""

    items: list[SnapshotTarget] = Field(default_factory=list)
    watchlist_id: int | None = None


class CreditRefreshRequest(BaseModel):
    """批次更新資券餘額與或有券源請求。"""

    codes: list[str] = Field(default_factory=list)


class SqlQueryRequest(BaseModel):
    """執行唯讀 DuckDB SQL 查詢請求。"""

    sql: str = Field(min_length=1)
    limit: int = Field(default=500, ge=1, le=2000)


class CsvExportRequest(BaseModel):
    """CSV（UTF-8 BOM）匯出請求。"""

    dataset: Literal["realized", "positions", "daily_quotes", "punish", "notice", "sql"] = "realized"
    start_date: str = ""
    end_date: str = ""
    keyword: str = ""
    pnl_filter: str = "all"
    sort_by: str = "date_desc"
    sql: str = ""
    limit: int = Field(default=2000, ge=1, le=10000)
    filename: str = ""


class RealizedQueryParams(BaseModel):
    """已實現損益查詢與分頁參數。"""

    start_date: str = ""
    end_date: str = ""
    keyword: str = ""
    pnl_filter: str = "all"
    sort_by: str = "date_desc"
    page: int = Field(default=1, ge=1)
    page_size: int = Field(default=50, ge=1, le=500)


class KBarQueryParams(BaseModel):
    """K 棒查詢參數。"""

    code: str = Field(min_length=1)
    region: str = "TW"
    security_type: str = "STK"
    start: str = ""
    end: str = ""
    interval: str = "1d"
    limit: int = Field(default=500, ge=1, le=2000)
    refresh: bool = False


class TicksQueryParams(BaseModel):
    """逐筆 Ticks 查詢參數。"""

    code: str = Field(min_length=1)
    region: str = "TW"
    date: str = ""
    last_cnt: int | None = Field(default=None, ge=1, le=5000)
    time_start: str = ""
    time_end: str = ""


class ScannerQueryParams(BaseModel):
    """排行榜查詢參數。"""

    scanner_type: str = "AmountRank"
    date: str = ""
    count: int = Field(default=50, ge=1, le=200)
    ascending: bool | None = None
    descending: bool = True
    refresh: bool = False


class DailyQuotesQueryParams(BaseModel):
    """全市場每日行情查詢參數。"""

    date: str = ""
    keyword: str = ""
    min_amount: float = Field(default=0.0, ge=0.0)
    min_amplitude: float = Field(default=0.0, ge=0.0)
    sort_by: str = "amount_desc"
    limit: int = Field(default=100, ge=1, le=2500)
    refresh: bool = False


class QuoteStreamQueryParams(BaseModel):
    """`/api/stream/quotes` SSE 連線參數。"""

    codes: str = ""
    region: str = "TW"
    security_type: str = "STK"
    quote_type: str = "tick"
    intraday_odd: bool = False


class StreamTarget(BaseModel):
    """即時串流標的識別。"""

    code: str = Field(min_length=1, max_length=24)
    region: str = Field(default="TW", min_length=2, max_length=8)
    security_type: str = Field(default="STK", min_length=2, max_length=8)


class StreamSubscriptionRequest(BaseModel):
    """更新零流量即時行情訂閱清單（總數嚴格上限 200）。"""

    ticks: list[StreamTarget] = Field(default_factory=list)
    bidasks: list[StreamTarget] = Field(default_factory=list)
    odd_lots: list[StreamTarget] = Field(default_factory=list)
    kbars: list[StreamTarget] = Field(default_factory=list)
    index_streams: bool = False
    index_codes: list[str] = Field(default_factory=lambda: ["IX0001"])
    scanner_signals: list[str] = Field(default_factory=list)
    scanner_exchanges: list[str] = Field(default_factory=lambda: ["TSE", "OTC"])
