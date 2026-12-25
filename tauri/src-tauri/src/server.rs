//! Embedded pure-Rust `axum` HTTP + SSE server implementing 100% of the Dahow API contract.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Path, Query, Request, State};
use axum::http::header::{ACCEPT, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::analytics::{
    duckdb_version, AnalyticsEngine, AnalyticsError, DailyQuotesQuery, KBarQuery, RealizedQuery,
};
use crate::config::{get_market_sessions, sanitize_error_message, taipei_now_iso, taipei_today_str};
use crate::shioaji::{ShioajiClient, ShioajiError, SHIOAJI_DEFAULT_VERSION};
use crate::storage::{Storage, StorageError};
use crate::stream_hub::{StreamHub, StreamSubscriptionRequest};
use crate::sync_engine::{SyncEngine, SyncJobRequest};

const SSE_HEARTBEAT_SECS: u64 = 15;

#[derive(Clone)]
pub struct AppState {
    pub db_path: PathBuf,
    pub token: String,
    pub storage: Storage,
    pub analytics: AnalyticsEngine,
    pub shioaji: ShioajiClient,
    pub sync_engine: SyncEngine,
    pub stream_hub: StreamHub,
}

impl AppState {
    pub fn new(db_path: PathBuf, token: String) -> Result<Self, StorageError> {
        let storage = Storage::new(&db_path)?;
        let analytics = AnalyticsEngine::new(&db_path);
        let shioaji = ShioajiClient::new();
        let sync_engine = SyncEngine::new(storage.clone(), shioaji.clone());
        let stream_hub = StreamHub::new(storage.clone(), shioaji.clone());
        Ok(Self {
            db_path,
            token,
            storage,
            analytics,
            shioaji,
            sync_engine,
            stream_hub,
        })
    }

    pub fn shutdown(&self) {
        self.sync_engine.cancel_all();
        self.stream_hub.shutdown();
        self.shioaji.shutdown();
    }
}

/// Builds the full `axum::Router` with CORS, token auth middleware, and all REST/SSE routes.
pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin.to_str().is_ok_and(is_allowed_origin)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            ACCEPT,
            CONTENT_TYPE,
            HeaderName::from_static("x-dahow-token"),
        ])
        .expose_headers([CONTENT_DISPOSITION])
        .allow_credentials(true);

    Router::new()
        // System & Sync
        .route("/api/health", get(get_health))
        .route("/api/meta", get(get_meta))
        .route("/api/usage", get(get_usage))
        .route("/api/sync/jobs", post(start_sync_job))
        .route("/api/sync/jobs/{job_id}", get(get_sync_job).delete(cancel_sync_job))
        .route("/api/sync/jobs/{job_id}/events", get(stream_sync_job_events))
        .route("/api/cache/clear", post(clear_cache))
        // Tab 1: Overview & Account
        .route("/api/overview/kpis", get(get_overview_kpis))
        .route("/api/overview/monthly", get(get_overview_monthly))
        .route("/api/overview/symbols", get(get_overview_symbols))
        .route("/api/overview/net-worth", get(get_overview_net_worth))
        .route("/api/account/balance", get(get_account_balance))
        .route("/api/account/settlements", get(get_account_settlements))
        .route("/api/account/trading-limits", get(get_account_trading_limits))
        // Tab 2 & 3: Realized & Positions
        .route("/api/realized", get(get_realized))
        .route("/api/realized/summary", get(get_realized_summary))
        .route("/api/realized/{pl_id}/details", get(get_realized_details))
        .route("/api/positions", get(get_positions))
        .route("/api/positions/dca-vs-lot", get(get_positions_dca_vs_lot))
        .route("/api/symbols/{code}/trades", get(get_symbol_trades))
        // Tab 4: Market Scanners, Daily Quotes, Snapshots & Watchlists
        .route("/api/market/scanners", get(get_market_scanners))
        .route("/api/market/daily-quotes", get(get_market_daily_quotes))
        .route("/api/market/snapshots/refresh", post(refresh_market_snapshots))
        .route("/api/watchlists", get(list_watchlists).post(create_watchlist))
        .route(
            "/api/watchlists/{watchlist_id}",
            patch(rename_watchlist).delete(delete_watchlist),
        )
        .route("/api/watchlists/{watchlist_id}/items", post(add_watchlist_item))
        .route(
            "/api/watchlists/{watchlist_id}/items/{code}",
            delete(delete_watchlist_item),
        )
        // Tab 5: Contracts, K-Bars & Ticks
        .route("/api/contracts/search", get(search_contracts))
        .route("/api/contracts/{region}/{code}/info", get(get_contract_info))
        .route("/api/market/kbars", get(get_market_kbars))
        .route("/api/market/ticks", get(get_market_ticks))
        // Tab 6: Index Components, Risk & Credit
        .route(
            "/api/market/index-components/{index_code}",
            get(get_index_components),
        )
        .route("/api/risk/radar", get(get_risk_radar))
        .route("/api/risk/punish", get(get_risk_punish))
        .route("/api/risk/notice", get(get_risk_notice))
        .route("/api/risk/credit", get(get_risk_credit))
        .route("/api/risk/credit/refresh", post(refresh_risk_credit))
        // Tab 7: Live Streaming (Zero-Quota SSE)
        .route(
            "/api/stream/subscriptions",
            get(get_stream_subscriptions)
                .post(set_stream_subscriptions)
                .delete(clear_stream_subscriptions),
        )
        .route("/api/stream/events", get(stream_events))
        .route("/api/stream/quotes", get(stream_quotes))
        // Tab 8: DuckDB SQL Workbench
        .route("/api/sql/presets", get(get_sql_presets))
        .route("/api/sql/query", post(run_sql_query))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            token_auth_middleware,
        ))
        .layer(cors)
        .with_state(state)
}

/// Binds `127.0.0.1:<port>` (ephemeral when `port == 0`) and spawns the Axum server task.
pub async fn start_server(
    state: AppState,
    port: u16,
) -> Result<(SocketAddr, oneshot::Sender<()>, JoinHandle<()>), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("Failed to bind 127.0.0.1:{port}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("Failed to read local server addr: {e}"))?;

    let router = build_router(state);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let handle = tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            eprintln!("[dahow-tauri] Embedded HTTP server error: {err}");
        }
    });

    Ok((local_addr, shutdown_tx, handle))
}

fn is_allowed_origin(origin: &str) -> bool {
    if origin == "tauri://localhost"
        || origin == "http://tauri.localhost"
        || origin == "https://tauri.localhost"
    {
        return true;
    }
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    let Some(host_port) = rest else {
        return false;
    };
    let host = host_port.split(':').next().unwrap_or("");
    host == "localhost" || host == "127.0.0.1"
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_query_token(query: Option<&str>) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "token" && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

async fn token_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.token.is_empty() || req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    let path = req.uri().path();
    if !path.starts_with("/api/") || path == "/api/health" {
        return next.run(req).await;
    }

    let provided = req
        .headers()
        .get("x-dahow-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| extract_query_token(req.uri().query()))
        .unwrap_or_default();

    if provided.is_empty() || !constant_time_eq(&provided, &state.token) {
        return api_error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "缺少或無效的本機存取權杖（X-Dahow-Token）",
        );
    }

    next.run(req).await
}

fn api_error(status: StatusCode, code: &str, message: impl AsRef<str>) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": sanitize_error_message(message.as_ref()),
            }
        })),
    )
        .into_response()
}

fn map_analytics_err(err: &AnalyticsError) -> Response {
    match err {
        AnalyticsError::ReadOnlySql(msg) => {
            api_error(StatusCode::BAD_REQUEST, "READONLY_SQL_ERROR", msg)
        }
        AnalyticsError::DuckDb(e) => {
            api_error(StatusCode::BAD_REQUEST, "SQL_EXECUTION_ERROR", e.to_string())
        }
    }
}

fn map_storage_err(err: &StorageError) -> Response {
    match err {
        StorageError::InvalidDateRange => {
            api_error(StatusCode::BAD_REQUEST, "INVALID_DATE_RANGE", err.to_string())
        }
        StorageError::WatchlistNotFound(_) => {
            api_error(StatusCode::NOT_FOUND, "WATCHLIST_NOT_FOUND", err.to_string())
        }
        StorageError::DuplicateWatchlist(_) => {
            api_error(StatusCode::CONFLICT, "DUPLICATE_WATCHLIST", err.to_string())
        }
        StorageError::Sqlite(_) | StorageError::Io(_) => {
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "STORAGE_ERROR", err.to_string())
        }
    }
}

fn map_shioaji_err(err: &ShioajiError) -> Response {
    let status = StatusCode::from_u16(err.status_code).unwrap_or(StatusCode::BAD_GATEWAY);
    api_error(status, err.code, &err.message)
}

async fn run_blocking<T, E, F>(f: F) -> Result<T, Response>
where
    T: Send + 'static,
    E: Send + 'static,
    F: FnOnce() -> Result<T, E> + Send + 'static,
    E: FnIntoError,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(err)) => Err(err.into_response_err()),
        Err(join_err) => Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "TASK_JOIN_ERROR",
            format!("背景分析執行失敗：{join_err}"),
        )),
    }
}

trait FnIntoError {
    fn into_response_err(self) -> Response;
}

impl FnIntoError for AnalyticsError {
    fn into_response_err(self) -> Response {
        map_analytics_err(&self)
    }
}

impl FnIntoError for StorageError {
    fn into_response_err(self) -> Response {
        map_storage_err(&self)
    }
}

// ==================== Handlers: System & Sync ====================

async fn get_health(State(state): State<AppState>) -> Json<Value> {
    let meta = state.storage.get_meta().unwrap_or_default();
    let online_ready = state.shioaji.can_go_online();
    let signed = meta
        .get("signed")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let version = state.shioaji.version();
    Json(json!({
        "status": "ok",
        "duckdb_version": duckdb_version(),
        "shioaji_version": if version.is_empty() { SHIOAJI_DEFAULT_VERSION.to_string() } else { version },
        "db_path": state.db_path.to_string_lossy(),
        "read_only": true,
        "signed": signed,
        "connected": state.stream_hub.is_connected(),
        "offline_mode": !online_ready,
        "has_credentials": online_ready,
        "active_subscriptions": state.stream_hub.active_subscription_count(),
    }))
}

async fn get_meta(State(state): State<AppState>) -> Response {
    let storage = state.storage.clone();
    let cache_stats = match run_blocking(move || storage.get_cache_stats()).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let usage = state.sync_engine.get_usage_status(false).await;
    let offline = state.shioaji.is_offline_mode();
    let stats_val = serde_json::to_value(&cache_stats).unwrap_or(Value::Null);
    let mut obj = stats_val.as_object().cloned().unwrap_or_default();
    obj.insert("cache_stats".to_string(), stats_val);
    obj.insert("usage_mb".to_string(), usage["usage_mb"].clone());
    obj.insert("usage_limit_mb".to_string(), usage["usage_limit_mb"].clone());
    obj.insert("remaining_mb".to_string(), usage["remaining_mb"].clone());
    obj.insert("connections".to_string(), usage["connections"].clone());
    obj.insert("quota_warning".to_string(), usage["quota_warning"].clone());
    obj.insert(
        "active_subscriptions".to_string(),
        json!(state.stream_hub.active_subscription_count()),
    );
    obj.insert(
        "market_session".to_string(),
        serde_json::to_value(get_market_sessions()).unwrap_or(Value::Null),
    );
    obj.insert("read_only".to_string(), Value::Bool(true));
    obj.insert("offline".to_string(), Value::Bool(offline));
    obj.insert("offline_mode".to_string(), Value::Bool(offline));
    Json(Value::Object(obj)).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct RefreshQuery {
    #[serde(default)]
    refresh: bool,
}

async fn get_usage(State(state): State<AppState>, Query(q): Query<RefreshQuery>) -> Json<Value> {
    Json(state.sync_engine.get_usage_status(q.refresh).await)
}

async fn start_sync_job(
    State(state): State<AppState>,
    Json(req): Json<SyncJobRequest>,
) -> Json<Value> {
    let job_id = state.sync_engine.start_job(req);
    Json(json!({ "job_id": job_id }))
}

async fn get_sync_job(State(state): State<AppState>, Path(job_id): Path<String>) -> Response {
    match state.sync_engine.get_job(&job_id) {
        Some(job) => Json(job).into_response(),
        None => api_error(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            format!("找不到同步工作：{job_id}"),
        ),
    }
}

async fn cancel_sync_job(State(state): State<AppState>, Path(job_id): Path<String>) -> Response {
    if state.sync_engine.cancel_job(&job_id) {
        Json(json!({ "cancelled": true, "job_id": job_id })).into_response()
    } else {
        api_error(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            format!("找不到同步工作：{job_id}"),
        )
    }
}

async fn stream_sync_job_events(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Response {
    let Some((snapshot, mut rx)) = state.sync_engine.subscribe_job(&job_id) else {
        return api_error(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            format!("找不到同步工作：{job_id}"),
        );
    };

    let event_stream = async_stream_sync(snapshot, &mut rx);
    Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(SSE_HEARTBEAT_SECS))
                .text("heartbeat"),
        )
        .into_response()
}

fn async_stream_sync(
    snapshot: crate::sync_engine::SyncJobState,
    rx: &mut tokio::sync::broadcast::Receiver<crate::sync_engine::SyncSseEvent>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let rx_owned = rx.resubscribe();
    // If the job already reached a terminal state before the SSE client connected, emit immediately.
    let initial_terminal: Option<Event> = match snapshot.status.as_str() {
        "done" | "cancelled" => Some(
            Event::default()
                .event("done")
                .data(
                    json!({
                        "job_id": snapshot.job_id,
                        "status": snapshot.status,
                        "report": snapshot.report,
                    })
                    .to_string(),
                ),
        ),
        "error" => Some(
            Event::default()
                .event("error")
                .data(
                    json!({
                        "job_id": snapshot.job_id,
                        "message": snapshot.error.unwrap_or(snapshot.message),
                    })
                    .to_string(),
                ),
        ),
        _ => None,
    };

    stream::unfold(
        (Some(initial_terminal), rx_owned, false),
        |(mut pending_term, mut receiver, finished)| async move {
            if finished {
                return None;
            }
            if let Some(Some(ev)) = pending_term.take() {
                return Some((Ok(ev), (None, receiver, true)));
            }
            loop {
                match receiver.recv().await {
                    Ok(msg) => {
                        let is_end = msg.event == "done" || msg.event == "error";
                        let ev = Event::default().event(msg.event).data(msg.data.to_string());
                        return Some((Ok(ev), (None, receiver, is_end)));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    )
}

#[derive(Debug, Default, Deserialize)]
struct CacheClearRequest {
    #[serde(default)]
    confirm: bool,
}

async fn clear_cache(
    State(state): State<AppState>,
    Json(req): Json<CacheClearRequest>,
) -> Response {
    if !req.confirm {
        return api_error(
            StatusCode::BAD_REQUEST,
            "CONFIRM_REQUIRED",
            "請傳入 confirm=true 以確認清除本地快取",
        );
    }
    let storage = state.storage.clone();
    match run_blocking(move || storage.clear_all_cache()).await {
        Ok(()) => Json(json!({ "cleared": true })).into_response(),
        Err(resp) => resp,
    }
}

// ==================== Handlers: Tab 1 Overview & Account ====================

#[derive(Debug, Default, Deserialize)]
struct OverviewFilterQuery {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    keyword: String,
    #[serde(default = "default_all")]
    pnl_filter: String,
}

fn default_all() -> String {
    "all".to_string()
}

async fn get_overview_kpis(
    State(state): State<AppState>,
    Query(q): Query<OverviewFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_overview_kpis(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(kpis) => Json(kpis).into_response(),
        Err(resp) => resp,
    }
}

async fn get_overview_monthly(
    State(state): State<AppState>,
    Query(q): Query<OverviewFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_monthly_pnl(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_overview_symbols(
    State(state): State<AppState>,
    Query(q): Query<OverviewFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_symbol_ranking(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_overview_net_worth(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_net_worth_history()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_account_balance(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_account_balance()).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

async fn get_account_settlements(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_settlements()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_account_trading_limits(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh {
        return Json(state.sync_engine.refresh_trading_limits().await).into_response();
    }
    let storage = state.storage.clone();
    let cached = match run_blocking(move || storage.get_latest_trading_limits()).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let sessions = get_market_sessions();
    let in_window = matches!(
        sessions.tw.as_str(),
        "pre_open" | "intraday" | "after_hours"
    );
    let body = match cached {
        None => json!({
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
            "stale": true,
            "within_trading_hours": in_window,
            "message": "尚無交易額度快取（交易額度僅於交易日 08:30-15:00 提供查詢）。",
        }),
        Some(row) => {
            let is_stale = row.snapshot_date != taipei_today_str();
            json!({
                "snapshot_date": row.snapshot_date,
                "trading_limit": row.trading_limit,
                "trading_used": row.trading_used,
                "trading_available": row.trading_available,
                "margin_limit": row.margin_limit,
                "margin_used": row.margin_used,
                "margin_available": row.margin_available,
                "short_limit": row.short_limit,
                "short_used": row.short_used,
                "short_available": row.short_available,
                "updated_at": row.updated_at,
                "stale": is_stale,
                "within_trading_hours": in_window,
                "message": if in_window { "" } else { "僅於交易日 08:30-15:00 更新，顯示最近快取值。" },
            })
        }
    };
    Json(body).into_response()
}

// ==================== Handlers: Tab 2 & 3 Realized & Positions ====================

#[derive(Debug, Default, Deserialize)]
struct RealizedQueryParams {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    keyword: String,
    #[serde(default = "default_all")]
    pnl_filter: String,
    #[serde(default = "default_date_desc")]
    sort_by: String,
    #[serde(default = "default_page")]
    page: i64,
    #[serde(default = "default_page_size")]
    page_size: i64,
}

fn default_date_desc() -> String {
    "date_desc".to_string()
}

fn default_page() -> i64 {
    1
}

fn default_page_size() -> i64 {
    50
}

async fn get_realized(
    State(state): State<AppState>,
    Query(q): Query<RealizedQueryParams>,
) -> Response {
    let analytics = state.analytics.clone();
    let query = RealizedQuery {
        start_date: q.start_date,
        end_date: q.end_date,
        keyword: q.keyword,
        pnl_filter: q.pnl_filter,
        sort_by: q.sort_by,
        page: q.page,
        page_size: q.page_size,
    };
    match run_blocking(move || analytics.get_realized_trades(&query)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

async fn get_realized_details(
    State(state): State<AppState>,
    Path(pl_id): Path<i64>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_realized_trade_details(pl_id)).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct RealizedSummaryParams {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    refresh: bool,
}

async fn get_realized_summary(
    State(state): State<AppState>,
    Query(q): Query<RealizedSummaryParams>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state
            .sync_engine
            .refresh_profit_loss_summary(&q.start_date, &q.end_date)
            .await
        {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_realized_summary(&q.start_date, &q.end_date)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct KeywordQuery {
    #[serde(default)]
    keyword: String,
}

async fn get_positions(
    State(state): State<AppState>,
    Query(q): Query<KeywordQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_positions_with_details(&q.keyword)).await {
        Ok((positions, settlements)) => Json(json!({
            "positions": positions,
            "settlements": settlements,
        }))
        .into_response(),
        Err(resp) => resp,
    }
}

async fn get_positions_dca_vs_lot(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_positions_dca_vs_lot()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_symbol_trades(State(state): State<AppState>, Path(code): Path<String>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_symbol_trades(&code)).await {
        Ok(payload) => Json(payload).into_response(),
        Err(resp) => resp,
    }
}

// ==================== Handlers: Tab 4 Scanners, Daily Quotes, Snapshots, Watchlists ====================

#[derive(Debug, Deserialize)]
struct ScannerQueryParams {
    #[serde(default = "default_amount_rank")]
    scanner_type: String,
    #[serde(default)]
    date: String,
    #[serde(default = "default_50")]
    count: i64,
    #[serde(default)]
    ascending: Option<bool>,
    #[serde(default = "default_true")]
    descending: bool,
    #[serde(default)]
    refresh: bool,
}

fn default_amount_rank() -> String {
    "AmountRank".to_string()
}

fn default_50() -> i64 {
    50
}

fn default_true() -> bool {
    true
}

async fn get_market_scanners(
    State(state): State<AppState>,
    Query(q): Query<ScannerQueryParams>,
) -> Response {
    let eff_descending = q.ascending.map_or(q.descending, |asc| !asc);
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state
            .sync_engine
            .refresh_scanners(&q.scanner_type, &q.date, eff_descending, q.count)
            .await
        {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_scanners(&q.scanner_type, &q.date, q.count)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Deserialize)]
struct DailyQuotesQueryParams {
    #[serde(default)]
    date: String,
    #[serde(default)]
    keyword: String,
    #[serde(default)]
    min_amount: f64,
    #[serde(default)]
    min_amplitude: f64,
    #[serde(default = "default_amount_desc")]
    sort_by: String,
    #[serde(default = "default_100")]
    limit: i64,
    #[serde(default)]
    refresh: bool,
}

fn default_amount_desc() -> String {
    "amount_desc".to_string()
}

fn default_100() -> i64 {
    100
}

async fn get_market_daily_quotes(
    State(state): State<AppState>,
    Query(q): Query<DailyQuotesQueryParams>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state.sync_engine.refresh_daily_quotes(&q.date).await {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    let query = DailyQuotesQuery {
        date: q.date,
        keyword: q.keyword,
        min_amount: q.min_amount,
        min_amplitude: q.min_amplitude,
        sort_by: q.sort_by,
        limit: q.limit,
    };
    match run_blocking(move || analytics.get_daily_quotes(&query)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Deserialize)]
struct SnapshotTarget {
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    code: String,
}

fn default_tw() -> String {
    "TW".to_string()
}

fn default_stk() -> String {
    "STK".to_string()
}

#[derive(Debug, Default, Deserialize)]
struct SnapshotRefreshRequest {
    #[serde(default)]
    items: Vec<SnapshotTarget>,
    #[serde(default)]
    watchlist_id: Option<i64>,
}

async fn refresh_market_snapshots(
    State(state): State<AppState>,
    Json(req): Json<SnapshotRefreshRequest>,
) -> Response {
    let mut targets: Vec<(String, String, String)> = req
        .items
        .into_iter()
        .map(|t| (t.region, t.security_type, t.code))
        .collect();

    if let Some(wl_id) = req.watchlist_id {
        for item in state.storage.list_watchlist_items(wl_id).unwrap_or_default() {
            targets.push((item.region, item.security_type, item.code));
        }
    }
    if targets.is_empty() {
        for wl in state.storage.list_watchlists().unwrap_or_default() {
            for item in state.storage.list_watchlist_items(wl.id).unwrap_or_default() {
                targets.push((item.region, item.security_type, item.code));
            }
        }
    }

    match state.sync_engine.refresh_snapshots(&targets).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => map_shioaji_err(&err),
    }
}

async fn list_watchlists(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_watchlists_with_snapshots()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Deserialize)]
struct WatchlistNameRequest {
    name: String,
}

async fn create_watchlist(
    State(state): State<AppState>,
    Json(req): Json<WatchlistNameRequest>,
) -> Response {
    let trimmed = req.name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return api_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "自選股群組名稱長度須介於 1 至 64 字元",
        );
    }
    let storage = state.storage.clone();
    let name = trimmed.to_string();
    match run_blocking(move || storage.create_watchlist(&name)).await {
        Ok(created) => (
            StatusCode::CREATED,
            Json(json!({
                "id": created.id,
                "name": created.name,
                "sort_order": created.sort_order,
                "item_count": created.item_count,
                "items": [],
            })),
        )
            .into_response(),
        Err(resp) => resp,
    }
}

async fn rename_watchlist(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
    Json(req): Json<WatchlistNameRequest>,
) -> Response {
    let trimmed = req.name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return api_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "自選股群組名稱長度須介於 1 至 64 字元",
        );
    }
    let storage = state.storage.clone();
    let name = trimmed.to_string();
    match run_blocking(move || storage.rename_watchlist(watchlist_id, &name)).await {
        Ok(updated) => Json(updated).into_response(),
        Err(resp) => resp,
    }
}

async fn delete_watchlist(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
) -> Response {
    let storage = state.storage.clone();
    match run_blocking(move || storage.delete_watchlist(watchlist_id)).await {
        Ok(true) => Json(json!({ "deleted": true, "id": watchlist_id })).into_response(),
        Ok(false) => api_error(
            StatusCode::NOT_FOUND,
            "WATCHLIST_NOT_FOUND",
            format!("找不到自選股群組：{watchlist_id}"),
        ),
        Err(resp) => resp,
    }
}

#[derive(Debug, Deserialize)]
struct WatchlistItemCreateRequest {
    code: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    #[serde(default)]
    note: String,
}

async fn add_watchlist_item(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
    Json(req): Json<WatchlistItemCreateRequest>,
) -> Response {
    if req.code.trim().is_empty() {
        return api_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "商品代碼不可為空",
        );
    }
    let storage = state.storage.clone();
    match run_blocking(move || {
        storage.add_watchlist_item(
            watchlist_id,
            &req.code,
            &req.region,
            &req.security_type,
            &req.note,
        )
    })
    .await
    {
        Ok(item) => (StatusCode::CREATED, Json(item)).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct WatchlistItemDeleteQuery {
    region: Option<String>,
    security_type: Option<String>,
}

async fn delete_watchlist_item(
    State(state): State<AppState>,
    Path((watchlist_id, code)): Path<(i64, String)>,
    Query(q): Query<WatchlistItemDeleteQuery>,
) -> Response {
    let storage = state.storage.clone();
    match run_blocking(move || {
        storage.remove_watchlist_item(
            watchlist_id,
            &code,
            q.region.as_deref(),
            q.security_type.as_deref(),
        )
    })
    .await
    {
        Ok(removed) => Json(json!({ "deleted": removed > 0, "removed_count": removed }))
            .into_response(),
        Err(resp) => resp,
    }
}

// ==================== Handlers: Tab 5 Contracts, K-Bars & Ticks ====================

#[derive(Debug, Deserialize)]
struct ContractSearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    security_type: String,
    #[serde(default = "default_50")]
    limit: i64,
}

async fn search_contracts(
    State(state): State<AppState>,
    Query(q): Query<ContractSearchQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.search_contracts(&q.q, &q.region, &q.security_type, q.limit)
    })
    .await
    {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct ContractInfoQuery {
    #[serde(default)]
    security_type: String,
    #[serde(default)]
    refresh: bool,
}

async fn get_contract_info(
    State(state): State<AppState>,
    Path((region, code)): Path<(String, String)>,
    Query(q): Query<ContractInfoQuery>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        let _ = state
            .sync_engine
            .refresh_contract_info(&region, &code, &q.security_type)
            .await;
    }

    let analytics = state.analytics.clone();
    let reg_c = region.clone();
    let code_c = code.clone();
    let sec_c = q.security_type.clone();
    let mut info = match run_blocking(move || analytics.get_contract_info(&reg_c, &code_c, &sec_c))
        .await
    {
        Ok(val) => val,
        Err(resp) => return resp,
    };

    if info.is_none()
        && !q.refresh
        && state.shioaji.can_go_online()
        && state
            .sync_engine
            .refresh_contract_info(&region, &code, &q.security_type)
            .await
    {
        let analytics2 = state.analytics.clone();
        let reg2 = region.clone();
        let code2 = code.clone();
        let sec2 = q.security_type.clone();
        info = run_blocking(move || analytics2.get_contract_info(&reg2, &code2, &sec2))
            .await
            .ok()
            .flatten();
    }

    match info {
        Some(val) => Json(val).into_response(),
        None => api_error(
            StatusCode::NOT_FOUND,
            "CONTRACT_NOT_FOUND",
            format!(
                "找不到商品資料：{}/{}",
                region.to_uppercase(),
                code.to_uppercase()
            ),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct KBarQueryParams {
    code: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    #[serde(default)]
    start: String,
    #[serde(default)]
    end: String,
    #[serde(default = "default_1d")]
    interval: String,
    #[serde(default = "default_500")]
    limit: i64,
    #[serde(default)]
    refresh: bool,
}

fn default_1d() -> String {
    "1d".to_string()
}

fn default_500() -> i64 {
    500
}

async fn get_market_kbars(
    State(state): State<AppState>,
    Query(q): Query<KBarQueryParams>,
) -> Response {
    let kq = KBarQuery {
        code: q.code.clone(),
        region: q.region.clone(),
        start: q.start.clone(),
        end: q.end.clone(),
        interval: q.interval.clone(),
        limit: q.limit,
    };
    let analytics = state.analytics.clone();
    let kq_c = kq.clone();
    let mut bars = match run_blocking(move || analytics.get_kbars_resampled(&kq_c)).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    if (q.refresh || bars.is_empty()) && state.shioaji.can_go_online() {
        if let Err(err) = state
            .sync_engine
            .fetch_and_cache_kbars(&q.region, &q.code, &q.start, &q.end, &q.security_type)
            .await
        {
            return map_shioaji_err(&err);
        }
        let analytics2 = state.analytics.clone();
        bars = match run_blocking(move || analytics2.get_kbars_resampled(&kq)).await {
            Ok(b) => b,
            Err(resp) => return resp,
        };
    }

    Json(bars).into_response()
}

#[derive(Debug, Deserialize)]
struct TicksQueryParams {
    code: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    last_cnt: Option<i64>,
    #[serde(default)]
    time_start: String,
    #[serde(default)]
    time_end: String,
}

async fn get_market_ticks(
    State(state): State<AppState>,
    Query(q): Query<TicksQueryParams>,
) -> Response {
    match state
        .sync_engine
        .fetch_ticks(
            &q.region,
            &q.code,
            &q.date,
            q.last_cnt,
            &q.time_start,
            &q.time_end,
        )
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(err) => map_shioaji_err(&err),
    }
}

// ==================== Handlers: Tab 6 Index Components, Risk & Credit ====================

async fn get_index_components(
    State(state): State<AppState>,
    Path(index_code): Path<String>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state.sync_engine.refresh_index_components(&index_code).await {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_index_components(&index_code)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

async fn get_risk_radar(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_risk_radar()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_risk_punish(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state.sync_engine.refresh_punish().await {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_punish_list()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

async fn get_risk_notice(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.can_go_online() {
        if let Err(err) = state.sync_engine.refresh_notice().await {
            return map_shioaji_err(&err);
        }
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_notice_list()).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct CreditListQuery {
    #[serde(default)]
    codes: String,
}

async fn get_risk_credit(
    State(state): State<AppState>,
    Query(q): Query<CreditListQuery>,
) -> Response {
    let code_list: Option<Vec<String>> = if q.codes.trim().is_empty() {
        None
    } else {
        Some(
            q.codes
                .split(',')
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect(),
        )
    };
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_credit_list(code_list.as_deref())).await {
        Ok(rows) => Json(rows).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Default, Deserialize)]
struct CreditRefreshRequest {
    #[serde(default)]
    codes: Vec<String>,
}

async fn refresh_risk_credit(
    State(state): State<AppState>,
    Json(req): Json<CreditRefreshRequest>,
) -> Response {
    let codes = if req.codes.is_empty() {
        state.storage.get_tracked_tw_stock_codes().unwrap_or_default()
    } else {
        req.codes
    };

    if !state.shioaji.can_go_online() {
        let analytics = state.analytics.clone();
        let items = run_blocking(move || analytics.get_credit_list(Some(&codes)))
            .await
            .unwrap_or_default();
        return Json(json!({
            "offline": true,
            "credit_count": 0,
            "short_source_count": 0,
            "items": items,
        }))
        .into_response();
    }

    match state.sync_engine.refresh_credit(&codes).await {
        Ok((c_cnt, s_cnt)) => {
            let analytics = state.analytics.clone();
            let items = run_blocking(move || analytics.get_credit_list(Some(&codes)))
                .await
                .unwrap_or_default();
            Json(json!({
                "offline": false,
                "credit_count": c_cnt,
                "short_source_count": s_cnt,
                "items": items,
            }))
            .into_response()
        }
        Err(err) => map_shioaji_err(&err),
    }
}

// ==================== Handlers: Tab 7 Live Streaming (Zero-Quota SSE) ====================

async fn get_stream_subscriptions(State(state): State<AppState>) -> Json<Value> {
    Json(state.stream_hub.get_state())
}

async fn set_stream_subscriptions(
    State(state): State<AppState>,
    Json(req): Json<StreamSubscriptionRequest>,
) -> Response {
    match state.stream_hub.apply_subscriptions(&req).await {
        Ok(val) => Json(val).into_response(),
        Err(msg) => api_error(StatusCode::BAD_REQUEST, "SUBSCRIPTION_LIMIT_EXCEEDED", msg),
    }
}

async fn clear_stream_subscriptions(State(state): State<AppState>) -> Json<Value> {
    state.stream_hub.unsubscribe_all().await;
    Json(state.stream_hub.get_state())
}

async fn stream_events(State(state): State<AppState>) -> Response {
    let initial_state = state.stream_hub.get_state();
    let rx = state.stream_hub.subscribe_events();
    let event_stream = build_quote_sse_stream(&initial_state, rx, None);
    Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(SSE_HEARTBEAT_SECS))
                .text("heartbeat"),
        )
        .into_response()
}

#[derive(Debug, Default, Deserialize)]
struct QuoteStreamQueryParams {
    #[serde(default)]
    codes: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    #[serde(default = "default_tick")]
    quote_type: String,
    #[serde(default)]
    intraday_odd: bool,
}

fn default_tick() -> String {
    "tick".to_string()
}

struct AdhocReleaseGuard {
    hub: StreamHub,
    keys: Vec<crate::stream_hub::ContractSubKey>,
}

impl Drop for AdhocReleaseGuard {
    fn drop(&mut self) {
        if self.keys.is_empty() {
            return;
        }
        let hub = self.hub.clone();
        let keys = std::mem::take(&mut self.keys);
        tokio::spawn(async move {
            hub.release_adhoc_quotes(&keys).await;
        });
    }
}

async fn stream_quotes(
    State(state): State<AppState>,
    Query(q): Query<QuoteStreamQueryParams>,
) -> Response {
    let codes: Vec<String> = q
        .codes
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let acquired = state
        .stream_hub
        .acquire_adhoc_quotes(
            &codes,
            &q.region,
            &q.security_type,
            &q.quote_type,
            q.intraday_odd,
        )
        .await;
    let guard = AdhocReleaseGuard {
        hub: state.stream_hub.clone(),
        keys: acquired,
    };
    let initial_state = state.stream_hub.get_state();
    let rx = state.stream_hub.subscribe_events();
    let event_stream = build_quote_sse_stream(&initial_state, rx, Some(guard));
    Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(SSE_HEARTBEAT_SECS))
                .text("heartbeat"),
        )
        .into_response()
}

fn build_quote_sse_stream(
    initial_state: &Value,
    rx: tokio::sync::broadcast::Receiver<crate::stream_hub::StreamBroadcastEvent>,
    guard: Option<AdhocReleaseGuard>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let connected_ev = Event::default()
        .event("connected")
        .data(initial_state.to_string());

    stream::unfold(
        (Some(connected_ev), rx, guard),
        |(mut initial, mut receiver, release_guard)| async move {
            if let Some(ev) = initial.take() {
                return Some((Ok(ev), (None, receiver, release_guard)));
            }
            loop {
                match tokio::time::timeout(
                    Duration::from_secs(SSE_HEARTBEAT_SECS),
                    receiver.recv(),
                )
                .await
                {
                    Ok(Ok(msg)) => {
                        let ev = Event::default().event(msg.event).data(msg.data.to_string());
                        return Some((Ok(ev), (None, receiver, release_guard)));
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
                    Err(_) => {
                        let ev = Event::default()
                            .event("status")
                            .data(json!({ "ts": taipei_now_iso(), "heartbeat": true }).to_string());
                        return Some((Ok(ev), (None, receiver, release_guard)));
                    }
                }
            }
        },
    )
}

// ==================== Handlers: Tab 8 DuckDB SQL Workbench ====================

async fn get_sql_presets(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_sql_presets_and_schema()).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Debug, Deserialize)]
struct SqlQueryRequest {
    sql: String,
    #[serde(default = "default_500_usize")]
    limit: usize,
}

fn default_500_usize() -> usize {
    500
}

async fn run_sql_query(
    State(state): State<AppState>,
    Json(req): Json<SqlQueryRequest>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.run_custom_sql(&req.sql, req.limit)).await {
        Ok(val) => Json(val).into_response(),
        Err(resp) => resp,
    }
}
