"""FastAPI 共用本機唯讀後端應用程式（REST JSON + SSE + UTF-8-SIG CSV 匯出 + 選擇性靜態 SPA 託管）。"""

import asyncio
import contextlib
import csv
import io
import json
import secrets
from contextlib import asynccontextmanager
from dataclasses import asdict
from typing import TYPE_CHECKING, Annotated, Any

import duckdb
from fastapi import FastAPI, Query, Request, Response

if TYPE_CHECKING:
    from collections.abc import AsyncGenerator, Awaitable, Callable
from fastapi.exceptions import RequestValidationError
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse
from sse_starlette.sse import EventSourceResponse
from starlette.exceptions import HTTPException as StarletteHTTPException

from dahow_backend.analytics import (
    DUCKDB_VERSION,
    AnalyticsEngine,
    DailyQuotesQuery,
    KBarQuery,
    ReadOnlySqlError,
    RealizedQuery,
)
from dahow_backend.config import (
    BackendConfig,
    get_market_sessions,
    has_shioaji_credentials,
    sanitize_error_message,
    taipei_now,
)
from dahow_backend.schemas import (
    CacheClearRequest,
    CreditRefreshRequest,
    CsvExportRequest,
    DailyQuotesQueryParams,
    KBarQueryParams,
    QuoteStreamQueryParams,
    RealizedQueryParams,
    ScannerQueryParams,
    SelectiveSyncRequest,
    SnapshotRefreshRequest,
    SqlQueryRequest,
    StreamSubscriptionRequest,
    SyncJobRequest,
    TicksQueryParams,
    WatchlistCreateRequest,
    WatchlistItemCreateRequest,
    WatchlistRenameRequest,
)
from dahow_backend.shioaji_service import (
    SHIOAJI_VERSION,
    ReadOnlyServiceError,
    ReadOnlyShioajiService,
    ScannerFetchParams,
    SyncJobManager,
    SyncRequestParams,
    TicksFetchParams,
)
from dahow_backend.storage import (
    DuplicateWatchlistNameError,
    InvalidDateRangeError,
    Storage,
    WatchlistNotFoundError,
)
from dahow_backend.streaming import QuoteStreamHub, SubscriptionLimitError

_CORS_ORIGIN_REGEX = r"^(https?://(localhost|127\.0\.0\.1)(:\d+)?|tauri://localhost|https?://tauri\.localhost)$"
_SSE_HEARTBEAT_SEC = 15.0


def _error_response(status_code: int, code: str, message: str) -> JSONResponse:
    return JSONResponse(
        status_code=status_code,
        content={"error": {"code": code, "message": sanitize_error_message(message)}},
    )


def _rows_to_csv_bytes(columns: list[str], rows: list[list[Any]]) -> bytes:
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow(columns)
    for row in rows:
        writer.writerow(["" if v is None else v for v in row])
    return buf.getvalue().encode("utf-8-sig")


def _dicts_to_csv_bytes(items: list[dict[str, Any]], fallback_columns: list[str] | None = None) -> bytes:
    if not items:
        return _rows_to_csv_bytes(fallback_columns or [], [])
    cols = [k for k in items[0] if k != "lots"]
    rows = [[item.get(col) for col in cols] for item in items]
    return _rows_to_csv_bytes(cols, rows)


def _inject_bootstrap_html(html_text: str, token: str) -> str:
    payload = json.dumps({"baseUrl": "", "token": token, "readOnly": True}, ensure_ascii=False)
    script = f"<script>window.__DAHOW_CONFIG__ = {payload};</script>"
    if "</head>" in html_text:
        return html_text.replace("</head>", f"{script}\n</head>", 1)
    return f"{script}\n{html_text}"


def _build_csv_export(analytics: AnalyticsEngine, req: CsvExportRequest) -> Response:
    stamp = taipei_now().strftime("%Y%m%d_%H%M%S")
    dataset = req.dataset
    if dataset == "realized":
        items = analytics.get_realized_trades_all(
            RealizedQuery(
                start_date=req.start_date,
                end_date=req.end_date,
                keyword=req.keyword,
                pnl_filter=req.pnl_filter,
                sort_by=req.sort_by,
            ),
            limit=req.limit,
        )
        content = _dicts_to_csv_bytes(items, ["date", "code", "name", "quantity", "sell_price", "pnl", "return_pct"])
        default_name = f"dahow_realized_{stamp}.csv"
    elif dataset == "positions":
        positions, _ = analytics.get_positions_with_details(keyword=req.keyword)
        content = _dicts_to_csv_bytes(
            positions,
            ["code", "name", "quantity", "avg_price", "last_price", "total_cost", "market_value", "pnl"],
        )
        default_name = f"dahow_positions_{stamp}.csv"
    elif dataset == "daily_quotes":
        dq = analytics.get_daily_quotes(DailyQuotesQuery(keyword=req.keyword, limit=req.limit))
        content = _dicts_to_csv_bytes(
            dq["items"],
            ["trade_date", "code", "name", "open", "high", "low", "close", "volume", "amount"],
        )
        default_name = f"dahow_daily_quotes_{stamp}.csv"
    elif dataset == "punish":
        items = analytics.get_punish_list()
        content = _dicts_to_csv_bytes(items, ["code", "name", "start_date", "end_date", "interval", "description"])
        default_name = f"dahow_punish_{stamp}.csv"
    elif dataset == "notice":
        items = analytics.get_notice_list()
        content = _dicts_to_csv_bytes(items, ["code", "name", "announced_date", "close", "reason"])
        default_name = f"dahow_notice_{stamp}.csv"
    else:
        res = analytics.run_custom_sql(req.sql, limit=min(req.limit, 2000))
        content = _rows_to_csv_bytes(res["columns"], res["rows"])
        default_name = f"dahow_sql_{stamp}.csv"

    safe_name = (req.filename.strip() or default_name).replace('"', "").replace("\r", "").replace("\n", "")
    if not safe_name.lower().endswith(".csv"):
        safe_name = f"{safe_name}.csv"
    return Response(
        content=content,
        media_type="text/csv; charset=utf-8-sig",
        headers={"Content-Disposition": f'attachment; filename="{safe_name}"'},
    )


def _dispatch_selective_sync(
    storage: Storage,
    shioaji_service: ReadOnlyShioajiService,
    req: SelectiveSyncRequest,
) -> dict[str, Any]:
    scope = req.scope
    handlers: dict[str, Callable[[], dict[str, Any]]] = {
        "accounting": lambda: {
            "scope": scope,
            "synced": True,
            "report": asdict(
                shioaji_service.run_incremental_sync(
                    SyncRequestParams(
                        begin_date=req.begin_date,
                        end_date=req.end_date,
                        scopes=("realized", "positions", "summary", "trading_limits"),
                    )
                )
            ),
        },
        "daily_quotes": lambda: {"scope": scope, "count": shioaji_service.refresh_daily_quotes(req.date)},
        "scanners": lambda: _run_scanner_selective(shioaji_service, req),
        "credit": lambda: _run_credit_selective(storage, shioaji_service, req),
        "punish": lambda: {"scope": scope, "count": shioaji_service.refresh_punish()},
        "notice": lambda: {"scope": scope, "count": shioaji_service.refresh_notice()},
        "index_components": lambda: _run_index_selective(shioaji_service, req),
        "kbars": lambda: {
            "scope": scope,
            "code": req.code.upper(),
            "count": shioaji_service.fetch_and_cache_kbars(
                region=req.region,
                code=req.code,
                start=req.begin_date,
                end=req.end_date,
                security_type=req.security_type,
            ),
        },
        "ticks": lambda: shioaji_service.fetch_ticks(TicksFetchParams(region=req.region, code=req.code, date=req.date)),
        "snapshots": lambda: shioaji_service.refresh_snapshots(
            [(req.region, req.security_type, c) for c in (req.codes or ([req.code] if req.code else []))]
        ),
        "trading_limits": shioaji_service.refresh_trading_limits,
        "summary": lambda: {
            "scope": scope,
            "count": shioaji_service.refresh_profit_loss_summary(req.begin_date, req.end_date),
        },
    }
    return handlers[scope]()


def _run_scanner_selective(service: ReadOnlyShioajiService, req: SelectiveSyncRequest) -> dict[str, Any]:
    trade_date, cnt = service.refresh_scanners(
        ScannerFetchParams(
            scanner_type=req.scanner_type,
            date=req.date,
            count=req.count,
            descending=req.descending,
        )
    )
    return {"scope": req.scope, "scanner_type": req.scanner_type, "trade_date": trade_date, "count": cnt}


def _run_credit_selective(
    storage: Storage,
    service: ReadOnlyShioajiService,
    req: SelectiveSyncRequest,
) -> dict[str, Any]:
    codes = req.codes or storage.get_tracked_tw_stock_codes()
    c_cnt, s_cnt = service.refresh_credit(codes)
    return {"scope": req.scope, "credit_count": c_cnt, "short_source_count": s_cnt}


def _run_index_selective(service: ReadOnlyShioajiService, req: SelectiveSyncRequest) -> dict[str, Any]:
    e_cnt, g_cnt = service.refresh_index_components(req.index_code)
    return {"scope": req.scope, "index_code": req.index_code, "components": e_cnt, "industries": g_cnt}


def _register_domain_exception_handlers(app: FastAPI) -> None:
    @app.exception_handler(ReadOnlySqlError)
    async def handle_sql_error(_request: Request, exc: ReadOnlySqlError) -> JSONResponse:
        return _error_response(400, "READONLY_SQL_ERROR", str(exc))

    @app.exception_handler(duckdb.Error)
    async def handle_duckdb_error(_request: Request, exc: duckdb.Error) -> JSONResponse:
        return _error_response(400, "SQL_EXECUTION_ERROR", str(exc))

    @app.exception_handler(ReadOnlyServiceError)
    async def handle_service_error(_request: Request, exc: ReadOnlyServiceError) -> JSONResponse:
        return _error_response(exc.status_code, exc.code, str(exc))

    @app.exception_handler(WatchlistNotFoundError)
    async def handle_wl_not_found(_request: Request, exc: WatchlistNotFoundError) -> JSONResponse:
        return _error_response(404, "WATCHLIST_NOT_FOUND", str(exc))

    @app.exception_handler(DuplicateWatchlistNameError)
    async def handle_wl_dup(_request: Request, exc: DuplicateWatchlistNameError) -> JSONResponse:
        return _error_response(409, "DUPLICATE_WATCHLIST", str(exc))


def _register_http_exception_handlers(app: FastAPI) -> None:
    @app.exception_handler(InvalidDateRangeError)
    async def handle_bad_date(_request: Request, exc: InvalidDateRangeError) -> JSONResponse:
        return _error_response(400, "INVALID_DATE_RANGE", str(exc))

    @app.exception_handler(SubscriptionLimitError)
    async def handle_sub_limit(_request: Request, exc: SubscriptionLimitError) -> JSONResponse:
        return _error_response(400, "SUBSCRIPTION_LIMIT_EXCEEDED", str(exc))

    @app.exception_handler(RequestValidationError)
    async def handle_validation(_request: Request, exc: RequestValidationError) -> JSONResponse:
        return _error_response(422, "VALIDATION_ERROR", str(exc.errors()))

    @app.exception_handler(StarletteHTTPException)
    async def handle_http_exc(_request: Request, exc: StarletteHTTPException) -> JSONResponse:
        return _error_response(exc.status_code, "HTTP_ERROR", str(exc.detail))

    @app.exception_handler(Exception)
    async def handle_unexpected(_request: Request, exc: Exception) -> JSONResponse:
        return _error_response(500, "INTERNAL_ERROR", f"伺服器內部錯誤：{exc}")


def create_app(config: BackendConfig | None = None) -> FastAPI:  # noqa: C901, PLR0915
    """建立並配置 Dahow 共用本機 FastAPI 應用程式。"""
    cfg = config or BackendConfig()
    cfg.validate()
    db_path = cfg.resolved_db_path()
    token = cfg.resolved_token()
    static_dir = cfg.static_dir.expanduser().resolve() if cfg.static_dir is not None else None

    storage = Storage(db_path)
    analytics = AnalyticsEngine(db_path)
    shioaji_service = ReadOnlyShioajiService(storage)
    sync_jobs = SyncJobManager(shioaji_service)
    stream_hub = QuoteStreamHub(storage)

    @asynccontextmanager
    async def lifespan(_app: FastAPI) -> AsyncGenerator[None]:
        try:
            yield
        finally:
            sync_jobs.cancel_all()
            stream_hub.shutdown()

    app = FastAPI(
        title="Dahow Read-Only Backend",
        version="0.1.0",
        description="永豐金 Shioaji 1.8.1 嚴格唯讀 + SQLite WAL + DuckDB 2.0+ 共用本機 API 與 SSE 服務",
        lifespan=lifespan,
    )

    app.state.config = cfg
    app.state.token = token
    app.state.storage = storage
    app.state.analytics = analytics
    app.state.shioaji_service = shioaji_service
    app.state.sync_jobs = sync_jobs
    app.state.stream_hub = stream_hub

    app.add_middleware(
        CORSMiddleware,
        allow_origin_regex=_CORS_ORIGIN_REGEX,
        allow_credentials=True,
        allow_methods=["*"],
        allow_headers=["*"],
        expose_headers=["Content-Disposition"],
    )

    @app.middleware("http")
    async def token_auth_middleware(
        request: Request,
        call_next: Callable[[Request], Awaitable[Response]],
    ) -> Response:
        if not token or request.method == "OPTIONS":
            return await call_next(request)
        path = request.url.path
        if not path.startswith("/api/") or path == "/api/health":
            return await call_next(request)
        provided = request.headers.get("X-Dahow-Token") or request.query_params.get("token") or ""
        if not provided or not secrets.compare_digest(provided, token):
            return _error_response(401, "UNAUTHORIZED", "缺少或無效的本機存取權杖（X-Dahow-Token）")
        return await call_next(request)

    _register_domain_exception_handlers(app)
    _register_http_exception_handlers(app)

    # ---------------- 8.1 系統狀態、配額與增量同步 ----------------
    @app.get("/api/health")
    def get_health() -> dict[str, Any]:
        meta = storage.get_meta()
        has_creds = has_shioaji_credentials()
        return {
            "status": "ok",
            "duckdb_version": DUCKDB_VERSION,
            "shioaji_version": SHIOAJI_VERSION,
            "db_path": str(db_path),
            "read_only": True,
            "signed": meta.get("signed", "").lower() == "true",
            "connected": stream_hub.is_connected,
            "offline_mode": not has_creds,
            "has_credentials": has_creds,
            "active_subscriptions": stream_hub.active_subscription_count,
        }

    @app.get("/api/bootstrap")
    def get_bootstrap() -> dict[str, Any]:
        return {
            "baseUrl": "",
            "token": token,
            "read_only": True,
            "static_dir_enabled": static_dir is not None,
        }

    @app.get("/api/meta")
    def get_meta() -> dict[str, Any]:
        stats = storage.get_cache_stats()
        usage = shioaji_service.get_usage_status(refresh=False)
        return {
            **stats,
            "usage_mb": usage["usage_mb"],
            "usage_limit_mb": usage["usage_limit_mb"],
            "remaining_mb": usage["remaining_mb"],
            "connections": usage["connections"],
            "quota_warning": usage["quota_warning"],
            "market_session": get_market_sessions(),
            "read_only": True,
            "offline_mode": not has_shioaji_credentials(),
        }

    @app.get("/api/usage")
    def get_usage(*, refresh: bool = False) -> dict[str, Any]:
        return shioaji_service.get_usage_status(refresh=refresh)

    @app.post("/api/sync/jobs")
    def start_sync_job(req: SyncJobRequest) -> dict[str, Any]:
        job_id = sync_jobs.start_job(
            SyncRequestParams(
                begin_date=req.begin_date,
                end_date=req.end_date,
                fetch_details=req.fetch_details,
                force=req.force,
                scopes=tuple(req.scopes),
            )
        )
        return {"job_id": job_id}

    @app.get("/api/sync/jobs/{job_id}")
    def get_sync_job(job_id: str) -> Response:
        state = sync_jobs.get_job(job_id)
        if state is None:
            return _error_response(404, "JOB_NOT_FOUND", f"找不到同步工作：{job_id}")
        return JSONResponse(content=state)

    @app.delete("/api/sync/jobs/{job_id}")
    def cancel_sync_job(job_id: str) -> Response:
        ok = sync_jobs.cancel_job(job_id)
        if not ok:
            return _error_response(404, "JOB_NOT_FOUND", f"找不到同步工作：{job_id}")
        return JSONResponse(content={"cancelled": True, "job_id": job_id})

    @app.get("/api/sync/jobs/{job_id}/events")
    async def stream_sync_job_events(job_id: str, request: Request) -> Response:
        loop = asyncio.get_running_loop()
        queue = sync_jobs.subscribe(job_id, loop)
        if queue is None:
            return _error_response(404, "JOB_NOT_FOUND", f"找不到同步工作：{job_id}")

        async def event_gen() -> AsyncGenerator[dict[str, str]]:
            try:
                while True:
                    if await request.is_disconnected():
                        break
                    try:
                        msg = await asyncio.wait_for(queue.get(), timeout=_SSE_HEARTBEAT_SEC)
                    except TimeoutError:
                        yield {"event": "heartbeat", "data": json.dumps({"ts": taipei_now().isoformat()})}
                        continue
                    yield {"event": str(msg["event"]), "data": json.dumps(msg["data"], ensure_ascii=False)}
                    if msg["event"] in ("done", "error"):
                        break
            finally:
                sync_jobs.unsubscribe(job_id, queue)

        return EventSourceResponse(event_gen())

    @app.post("/api/sync/selective")
    def run_selective_sync(req: SelectiveSyncRequest) -> dict[str, Any]:
        return _dispatch_selective_sync(storage, shioaji_service, req)

    @app.post("/api/cache/clear")
    def clear_cache(req: CacheClearRequest) -> Response:
        if not req.confirm:
            return _error_response(400, "CONFIRM_REQUIRED", "請傳入 confirm=true 以確認清除本地快取")
        storage.clear_all_cache()
        return JSONResponse(content={"cleared": True})

    # ---------------- 8.2 Tab 1 總覽與帳務 ----------------
    @app.get("/api/overview/kpis")
    def get_overview_kpis(
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> dict[str, Any]:
        return dict(
            analytics.get_overview_kpis(
                start_date=start_date,
                end_date=end_date,
                keyword=keyword,
                pnl_filter=pnl_filter,
            )
        )

    @app.get("/api/overview/monthly")
    def get_overview_monthly(
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        return analytics.get_monthly_pnl(
            start_date=start_date,
            end_date=end_date,
            keyword=keyword,
            pnl_filter=pnl_filter,
        )

    @app.get("/api/overview/symbols")
    def get_overview_symbols(
        start_date: str = "",
        end_date: str = "",
        keyword: str = "",
        pnl_filter: str = "all",
    ) -> list[dict[str, Any]]:
        return analytics.get_symbol_ranking(
            start_date=start_date,
            end_date=end_date,
            keyword=keyword,
            pnl_filter=pnl_filter,
        )

    @app.get("/api/overview/net-worth")
    def get_overview_net_worth() -> list[dict[str, Any]]:
        return analytics.get_net_worth_history()

    @app.get("/api/account/settlements")
    def get_account_settlements() -> list[dict[str, Any]]:
        return analytics.get_settlements()

    @app.get("/api/account/balance")
    def get_account_balance() -> dict[str, Any]:
        return analytics.get_account_balance()

    @app.get("/api/account/trading-limits")
    def get_account_trading_limits(*, refresh: bool = False) -> dict[str, Any]:
        if refresh:
            return shioaji_service.refresh_trading_limits()
        cached = storage.get_latest_trading_limits()
        in_window = get_market_sessions()["tw"] in {"pre_open", "intraday", "after_hours"}
        if cached is None:
            return {
                "snapshot_date": "",
                "trading_limit": 0,
                "trading_used": 0,
                "trading_available": 0,
                "margin_limit": 0,
                "margin_used": 0,
                "margin_available": 0,
                "short_limit": 0,
                "short_used": 0,
                "short_available": 0,
                "updated_at": "",
                "stale": True,
                "within_trading_hours": in_window,
                "message": "尚無交易額度快取（交易額度僅於交易日 08:30-15:00 提供查詢）。",
            }
        return {
            **cached,
            "stale": cached["snapshot_date"] != taipei_now().date().isoformat(),
            "within_trading_hours": in_window,
            "message": "" if in_window else "僅於交易日 08:30-15:00 更新，顯示最近快取值。",
        }

    # ---------------- 8.3 Tab 2 目前持股與 Tab 3 已實現損益 ----------------
    @app.get("/api/positions")
    def get_positions(keyword: str = "") -> dict[str, Any]:
        positions, settlements = analytics.get_positions_with_details(keyword=keyword)
        return {"positions": positions, "settlements": settlements}

    @app.get("/api/positions/dca-vs-lot")
    def get_positions_dca_vs_lot() -> list[dict[str, Any]]:
        return analytics.get_positions_dca_vs_lot()

    @app.get("/api/realized/summary")
    def get_realized_summary(
        start_date: str = "",
        end_date: str = "",
        *,
        refresh: bool = False,
    ) -> dict[str, Any]:
        if refresh and has_shioaji_credentials():
            shioaji_service.refresh_profit_loss_summary(start_date, end_date)
        return analytics.get_realized_summary(start_date=start_date, end_date=end_date)

    @app.get("/api/realized")
    def get_realized(params: Annotated[RealizedQueryParams, Query()]) -> dict[str, Any]:
        return analytics.get_realized_trades(
            RealizedQuery(
                start_date=params.start_date,
                end_date=params.end_date,
                keyword=params.keyword,
                pnl_filter=params.pnl_filter,
                sort_by=params.sort_by,
                page=params.page,
                page_size=params.page_size,
            )
        )

    @app.get("/api/realized/{pl_id}/details")
    def get_realized_details(pl_id: int) -> list[dict[str, Any]]:
        return analytics.get_realized_trade_details(pl_id)

    # ---------------- 8.4 Tab 4 自選與快照 ----------------
    @app.get("/api/watchlists")
    def list_watchlists() -> list[dict[str, Any]]:
        return analytics.get_watchlists_with_snapshots()

    @app.post("/api/watchlists", status_code=201)
    def create_watchlist(req: WatchlistCreateRequest) -> dict[str, Any]:
        created = storage.create_watchlist(req.name)
        return {**created, "items": []}

    @app.patch("/api/watchlists/{watchlist_id}")
    def rename_watchlist(watchlist_id: int, req: WatchlistRenameRequest) -> dict[str, Any]:
        return dict(storage.rename_watchlist(watchlist_id, req.name))

    @app.delete("/api/watchlists/{watchlist_id}")
    def delete_watchlist(watchlist_id: int) -> Response:
        deleted = storage.delete_watchlist(watchlist_id)
        if not deleted:
            return _error_response(404, "WATCHLIST_NOT_FOUND", f"找不到自選股群組：{watchlist_id}")
        return JSONResponse(content={"deleted": True, "id": watchlist_id})

    @app.post("/api/watchlists/{watchlist_id}/items", status_code=201)
    def add_watchlist_item(watchlist_id: int, req: WatchlistItemCreateRequest) -> dict[str, Any]:
        item = storage.add_watchlist_item(
            watchlist_id,
            req.code,
            region=req.region,
            security_type=req.security_type,
            note=req.note,
        )
        return dict(item)

    @app.delete("/api/watchlists/{watchlist_id}/items/{code}")
    def delete_watchlist_item(
        watchlist_id: int,
        code: str,
        region: str | None = None,
        security_type: str | None = None,
    ) -> dict[str, Any]:
        removed = storage.remove_watchlist_item(watchlist_id, code, region=region, security_type=security_type)
        return {"deleted": removed > 0, "removed_count": removed}

    @app.post("/api/market/snapshots/refresh")
    def refresh_market_snapshots(req: SnapshotRefreshRequest) -> dict[str, Any]:
        targets: list[tuple[str, str, str]] = [(t.region, t.security_type, t.code) for t in req.items]
        if req.watchlist_id is not None:
            targets.extend(
                (item["region"], item["security_type"], item["code"])
                for item in storage.list_watchlist_items(req.watchlist_id)
            )
        if not targets:
            for wl in storage.list_watchlists():
                targets.extend(
                    (item["region"], item["security_type"], item["code"])
                    for item in storage.list_watchlist_items(wl["id"])
                )
        return shioaji_service.refresh_snapshots(targets)

    # ---------------- 8.5 Tab 5 合約、K 線與 Ticks ----------------
    @app.get("/api/contracts/search")
    def search_contracts(
        q: str = "",
        region: str = "",
        security_type: str = "",
        limit: Annotated[int, Query(ge=1, le=200)] = 50,
    ) -> list[dict[str, Any]]:
        return analytics.search_contracts(q=q, region=region, security_type=security_type, limit=limit)

    @app.get("/api/contracts/{region}/{code}/info")
    def get_contract_info(
        region: str,
        code: str,
        security_type: str = "",
        *,
        refresh: bool = False,
    ) -> Response:
        if refresh and has_shioaji_credentials():
            shioaji_service.refresh_contract_info(region, code, security_type=security_type)
        info = analytics.get_contract_info(region, code, security_type=security_type)
        if (
            info is None
            and not refresh
            and has_shioaji_credentials()
            and shioaji_service.refresh_contract_info(region, code, security_type=security_type)
        ):
            info = analytics.get_contract_info(region, code, security_type=security_type)
        if info is None:
            return _error_response(404, "CONTRACT_NOT_FOUND", f"找不到商品資料：{region.upper()}/{code.upper()}")
        return JSONResponse(content=info)

    @app.get("/api/market/kbars")
    def get_market_kbars(params: Annotated[KBarQueryParams, Query()]) -> list[dict[str, Any]]:
        query = KBarQuery(
            code=params.code,
            region=params.region,
            start=params.start,
            end=params.end,
            interval=params.interval,
            limit=params.limit,
        )
        bars = analytics.get_kbars_resampled(query)
        if (params.refresh or not bars) and has_shioaji_credentials():
            shioaji_service.fetch_and_cache_kbars(
                region=params.region,
                code=params.code,
                start=params.start,
                end=params.end,
                security_type=params.security_type,
            )
            bars = analytics.get_kbars_resampled(query)
        return bars

    @app.get("/api/market/ticks")
    def get_market_ticks(params: Annotated[TicksQueryParams, Query()]) -> dict[str, Any]:
        return shioaji_service.fetch_ticks(
            TicksFetchParams(
                code=params.code,
                region=params.region,
                date=params.date,
                last_cnt=params.last_cnt,
                time_start=params.time_start,
                time_end=params.time_end,
            )
        )

    # ---------------- 8.6 Tab 6 大盤結構與 Tab 7 風控監理 ----------------
    @app.get("/api/market/index-components/{index_code}")
    def get_index_components(index_code: str, *, refresh: bool = False) -> dict[str, Any]:
        if refresh and has_shioaji_credentials():
            shioaji_service.refresh_index_components(index_code)
        return analytics.get_index_components(index_code)

    @app.get("/api/market/scanners")
    def get_market_scanners(params: Annotated[ScannerQueryParams, Query()]) -> dict[str, Any]:
        eff_descending = (not params.ascending) if params.ascending is not None else params.descending
        if params.refresh and has_shioaji_credentials():
            shioaji_service.refresh_scanners(
                ScannerFetchParams(
                    scanner_type=params.scanner_type,
                    date=params.date,
                    count=params.count,
                    descending=eff_descending,
                )
            )
        return analytics.get_scanners(scanner_type=params.scanner_type, date=params.date, limit=params.count)

    @app.get("/api/market/daily-quotes")
    def get_market_daily_quotes(params: Annotated[DailyQuotesQueryParams, Query()]) -> dict[str, Any]:
        if params.refresh and has_shioaji_credentials():
            shioaji_service.refresh_daily_quotes(params.date)
        return analytics.get_daily_quotes(
            DailyQuotesQuery(
                date=params.date,
                keyword=params.keyword,
                min_amount=params.min_amount,
                min_amplitude=params.min_amplitude,
                sort_by=params.sort_by,
                limit=params.limit,
            )
        )

    @app.get("/api/risk/radar")
    def get_risk_radar() -> list[dict[str, Any]]:
        return analytics.get_risk_radar()

    @app.get("/api/risk/punish")
    def get_risk_punish(*, refresh: bool = False) -> list[dict[str, Any]]:
        if refresh and has_shioaji_credentials():
            shioaji_service.refresh_punish()
        return analytics.get_punish_list()

    @app.get("/api/risk/notice")
    def get_risk_notice(*, refresh: bool = False) -> list[dict[str, Any]]:
        if refresh and has_shioaji_credentials():
            shioaji_service.refresh_notice()
        return analytics.get_notice_list()

    @app.get("/api/risk/credit")
    def get_risk_credit(codes: str = "") -> list[dict[str, Any]]:
        code_list = [c.strip() for c in codes.split(",") if c.strip()] if codes else None
        return analytics.get_credit_list(code_list)

    @app.post("/api/risk/credit/refresh")
    def refresh_risk_credit(req: CreditRefreshRequest) -> dict[str, Any]:
        codes = req.codes or storage.get_tracked_tw_stock_codes()
        if not has_shioaji_credentials():
            return {
                "offline": True,
                "credit_count": 0,
                "short_source_count": 0,
                "items": analytics.get_credit_list(codes),
            }
        c_cnt, s_cnt = shioaji_service.refresh_credit(codes)
        return {
            "offline": False,
            "credit_count": c_cnt,
            "short_source_count": s_cnt,
            "items": analytics.get_credit_list(codes),
        }

    # ---------------- 8.7 Tab 8 DuckDB SQL 工作台與 CSV 匯出 ----------------
    @app.get("/api/sql/presets")
    def get_sql_presets() -> dict[str, Any]:
        return analytics.get_sql_presets_and_schema()

    @app.post("/api/sql/query")
    def run_sql_query(req: SqlQueryRequest) -> dict[str, Any]:
        return analytics.run_custom_sql(req.sql, limit=req.limit)

    @app.get("/api/export/csv")
    def export_csv_get(req: Annotated[CsvExportRequest, Query()]) -> Response:
        return _build_csv_export(analytics, req)

    @app.post("/api/export/csv")
    def export_csv_post(req: CsvExportRequest) -> Response:
        return _build_csv_export(analytics, req)

    # ---------------- 零流量即時串流（SSE） ----------------
    @app.get("/api/stream/subscriptions")
    def get_stream_subscriptions() -> dict[str, Any]:
        return stream_hub.get_state()

    @app.post("/api/stream/subscriptions")
    def set_stream_subscriptions(req: StreamSubscriptionRequest) -> dict[str, Any]:
        return stream_hub.apply_subscriptions(req)

    @app.delete("/api/stream/subscriptions")
    def clear_stream_subscriptions() -> dict[str, Any]:
        stream_hub.unsubscribe_all()
        return stream_hub.get_state()

    async def _sse_stream_generator(
        request: Request,
        *,
        adhoc_opts: tuple[list[str], str, str, str, bool] | None = None,
    ) -> AsyncGenerator[dict[str, str]]:
        loop = asyncio.get_running_loop()
        queue = stream_hub.register_client(loop)
        acquired = (
            stream_hub.acquire_adhoc_quotes(
                adhoc_opts[0],
                region=adhoc_opts[1],
                security_type=adhoc_opts[2],
                quote_type=adhoc_opts[3],
                intraday_odd=adhoc_opts[4],
            )
            if adhoc_opts is not None and len(adhoc_opts[0]) > 0
            else []
        )
        try:
            yield {"event": "connected", "data": json.dumps(stream_hub.get_state(), ensure_ascii=False)}
            while True:
                if await request.is_disconnected():
                    break
                try:
                    msg = await asyncio.wait_for(queue.get(), timeout=_SSE_HEARTBEAT_SEC)
                except TimeoutError:
                    yield {"event": "heartbeat", "data": json.dumps({"ts": taipei_now().isoformat()})}
                    continue
                yield {"event": str(msg["event"]), "data": json.dumps(msg["data"], ensure_ascii=False)}
        finally:
            stream_hub.unregister_client(queue)
            stream_hub.release_adhoc_quotes(acquired)

    @app.get("/api/stream/events")
    async def stream_events(request: Request) -> EventSourceResponse:
        return EventSourceResponse(_sse_stream_generator(request))

    @app.get("/api/stream/quotes")
    async def stream_quotes(
        request: Request,
        params: Annotated[QuoteStreamQueryParams, Query()],
    ) -> EventSourceResponse:
        code_list = [c.strip() for c in params.codes.split(",") if c.strip()] if params.codes else []
        opts = (code_list, params.region, params.security_type, params.quote_type, params.intraday_odd)
        return EventSourceResponse(_sse_stream_generator(request, adhoc_opts=opts))

    # ---------------- 選擇性靜態 SPA 託管（--static-dir，供 CEF / 瀏覽器同源載入） ----------------
    if static_dir is not None and static_dir.is_dir():
        resolved_static = static_dir.resolve()
        index_html_path = resolved_static / "index.html"

        @app.get("/{full_path:path}", include_in_schema=False)
        def serve_spa(full_path: str, request: Request) -> Response:
            if full_path.startswith("api/"):
                return _error_response(404, "NOT_FOUND", f"找不到端點：/{full_path}")

            candidate = (resolved_static / full_path).resolve()
            with contextlib.suppress(ValueError):
                candidate.relative_to(resolved_static)
                if full_path and candidate.is_file():
                    return FileResponse(candidate)

            if not index_html_path.is_file():
                return _error_response(404, "STATIC_INDEX_MISSING", "靜態目錄缺少 index.html")

            html_text = index_html_path.read_text(encoding="utf-8")
            provided_token = request.query_params.get("token", "")
            if not token or (provided_token and secrets.compare_digest(provided_token, token)):
                html_text = _inject_bootstrap_html(html_text, token)
            return HTMLResponse(content=html_text)

    return app
