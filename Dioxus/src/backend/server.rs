//! Embedded localhost `axum` HTTP + SSE server implementing 100% of the Dahow API contract.
//!
//! - Binds strictly to `127.0.0.1:0` with random `X-Dahow-Token` auth middleware
//!   (header `X-Dahow-Token` or `?token=` query parameter; `/api/health` is exempt).
//! - Offloads SQLite + DuckDB 2.0.1 queries onto `tokio::task::spawn_blocking`.
//! - Strictly READ-ONLY Shioaji and strictly ZERO win-rate fields anywhere.

use crate::backend::analytics::{
    AnalyticsEngine, AnalyticsError, DailyQuotesQuery, KBarQuery, RealizedQuery,
};
use crate::backend::shioaji::{ReadOnlyShioajiClient, ShioajiError};
use crate::backend::storage::{Storage, StorageError};
use crate::backend::stream_hub::{QuoteStreamHub, StreamSubscriptionReq};
use crate::backend::sync_engine::{SyncJobManager, SyncRequestParams, SyncService, SyncSseEvent};
use crate::backend::{
    get_market_sessions, has_shioaji_credentials, is_tw_trading_limits_window,
    sanitize_error_message, taipei_iso_now, taipei_today,
};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AppState {
    pub db_path: PathBuf,
    pub token: String,
    pub duckdb_version: String,
    pub storage: Storage,
    pub analytics: AnalyticsEngine,
    pub shioaji: Arc<ReadOnlyShioajiClient>,
    pub sync_service: SyncService,
    pub sync_jobs: SyncJobManager,
    pub stream_hub: QuoteStreamHub,
}

impl AppState {
    pub fn new(db_path: PathBuf, token: String) -> Result<Self, String> {
        let storage = Storage::new(db_path.clone()).map_err(|e| e.to_string())?;
        let analytics = AnalyticsEngine::new(db_path.clone());
        let duckdb_version = analytics.duckdb_version();
        let shioaji = Arc::new(ReadOnlyShioajiClient::new());
        let sync_service = SyncService::new(storage.clone(), shioaji.clone());
        let sync_jobs = SyncJobManager::new(sync_service.clone());
        let stream_hub = QuoteStreamHub::new(storage.clone(), shioaji.clone());
        Ok(Self {
            db_path,
            token,
            duckdb_version,
            storage,
            analytics,
            shioaji,
            sync_service,
            sync_jobs,
            stream_hub,
        })
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        // 8.1 Health, Meta, Quota & Sync Jobs
        .route("/api/health", get(get_health))
        .route("/api/meta", get(get_meta))
        .route("/api/usage", get(get_usage))
        .route("/api/sync/jobs", post(start_sync_job))
        .route(
            "/api/sync/jobs/{job_id}",
            get(get_sync_job).delete(cancel_sync_job),
        )
        .route("/api/sync/jobs/{job_id}/events", get(stream_sync_job_events))
        .route("/api/cache/clear", post(clear_cache))
        // 8.2 Tab 1: Overview & Account
        .route("/api/overview/kpis", get(get_overview_kpis))
        .route("/api/overview/monthly", get(get_overview_monthly))
        .route("/api/overview/symbols", get(get_overview_symbols))
        .route("/api/overview/net-worth", get(get_overview_net_worth))
        .route("/api/account/balance", get(get_account_balance))
        .route("/api/account/settlements", get(get_account_settlements))
        .route("/api/account/trading-limits", get(get_account_trading_limits))
        // 8.3 Tab 2 Realized & Tab 3 Positions
        .route("/api/positions", get(get_positions))
        .route("/api/positions/dca-vs-lot", get(get_positions_dca_vs_lot))
        .route("/api/realized", get(get_realized))
        .route("/api/realized/summary", get(get_realized_summary))
        .route("/api/realized/{pl_id}/details", get(get_realized_details))
        // 8.4 Tab 4 Watchlists, Scanners & Daily Quotes
        .route("/api/watchlists", get(list_watchlists).post(create_watchlist))
        .route(
            "/api/watchlists/{watchlist_id}",
            delete(delete_watchlist).patch(rename_watchlist),
        )
        .route("/api/watchlists/{watchlist_id}/items", post(add_watchlist_item))
        .route(
            "/api/watchlists/{watchlist_id}/items/{code}",
            delete(delete_watchlist_item),
        )
        .route("/api/market/snapshots/refresh", post(refresh_snapshots))
        .route("/api/market/scanners", get(get_market_scanners))
        .route("/api/market/daily-quotes", get(get_market_daily_quotes))
        // 8.5 Tab 5 Contracts Search / Info, K-Bars & Historical Ticks
        .route("/api/contracts/search", get(search_contracts))
        .route("/api/contracts/{region}/{code}/info", get(get_contract_info))
        .route("/api/market/kbars", get(get_market_kbars))
        .route("/api/market/ticks", get(get_market_ticks))
        // 8.6 Tab 6 Risk & Chips + Index Components
        .route(
            "/api/market/index-components/{index_code}",
            get(get_index_components),
        )
        .route("/api/risk/radar", get(get_risk_radar))
        .route("/api/risk/punish", get(get_risk_punish))
        .route("/api/risk/notice", get(get_risk_notice))
        .route("/api/risk/credit", get(get_risk_credit))
        .route("/api/risk/credit/refresh", post(refresh_risk_credit))
        // 8.7 Tab 7 Zero-Quota SSE Stream
        .route(
            "/api/stream/subscriptions",
            get(get_stream_subscriptions)
                .post(set_stream_subscriptions)
                .delete(clear_stream_subscriptions),
        )
        .route("/api/stream/events", get(stream_events))
        .route("/api/stream/quotes", get(stream_quotes))
        // 8.8 Tab 8 DuckDB SQL Studio
        .route("/api/sql/presets", get(get_sql_presets))
        .route("/api/sql/query", post(run_sql_query))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            token_auth_middleware,
        ))
        .with_state(state)
}

// =============================================================================
// Auth Middleware & Error Helpers
// =============================================================================

async fn token_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.token.is_empty() {
        return next.run(req).await;
    }
    let path = req.uri().path();
    if !path.starts_with("/api/") || path == "/api/health" {
        return next.run(req).await;
    }

    let provided = extract_token(req.headers(), req.uri().query());
    if !constant_time_eq(provided.as_bytes(), state.token.as_bytes()) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "缺少或無效的本機存取權杖（X-Dahow-Token）",
        );
    }
    next.run(req).await
}

fn extract_token(headers: &HeaderMap, query: Option<&str>) -> String {
    if let Some(val) = headers.get("X-Dahow-Token").and_then(|v| v.to_str().ok()) {
        if !val.is_empty() {
            return val.to_string();
        }
    }
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "token" && !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    String::new()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    let body = json!({
        "error": {
            "code": code,
            "message": sanitize_error_message(message),
        }
    });
    (status, Json(body)).into_response()
}

fn analytics_err(e: AnalyticsError) -> Response {
    match e {
        AnalyticsError::ReadOnlySql(m) => {
            error_response(StatusCode::BAD_REQUEST, "READONLY_SQL_ERROR", &m)
        }
        AnalyticsError::DuckDb(m) => {
            error_response(StatusCode::BAD_REQUEST, "SQL_EXECUTION_ERROR", &m)
        }
    }
}

fn storage_err(e: StorageError) -> Response {
    match e {
        StorageError::InvalidDateRange(m) => {
            error_response(StatusCode::BAD_REQUEST, "INVALID_DATE_RANGE", &m)
        }
        StorageError::WatchlistNotFound(id) => error_response(
            StatusCode::NOT_FOUND,
            "WATCHLIST_NOT_FOUND",
            &format!("找不到自選股群組：{id}"),
        ),
        StorageError::DuplicateWatchlist(name) => error_response(
            StatusCode::CONFLICT,
            "DUPLICATE_WATCHLIST",
            &format!("自選股群組名稱已存在：{name}"),
        ),
        StorageError::Sqlite(m) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "STORAGE_ERROR", &m)
        }
    }
}

fn shioaji_err(e: ShioajiError) -> Response {
    let status = StatusCode::from_u16(e.status_code).unwrap_or(StatusCode::BAD_GATEWAY);
    error_response(status, &e.code, &e.message)
}

async fn run_blocking<F, T>(f: F) -> Result<T, Response>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "BLOCKING_TASK_ERROR",
            &format!("背景工作執行失敗：{e}"),
        )
    })
}

// =============================================================================
// Query & Body Structs
// =============================================================================

#[derive(Deserialize, Default)]
struct RefreshQuery {
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize, Default)]
struct TradeFilterQuery {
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

#[derive(Deserialize, Default)]
struct KeywordQuery {
    #[serde(default)]
    keyword: String,
}

#[derive(Deserialize)]
struct RealizedListQuery {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    keyword: String,
    #[serde(default = "default_all")]
    pnl_filter: String,
    #[serde(default = "default_sort_date_desc")]
    sort_by: String,
    #[serde(default = "default_one")]
    page: usize,
    #[serde(default = "default_fifty")]
    page_size: usize,
}

fn default_sort_date_desc() -> String {
    "date_desc".to_string()
}

fn default_one() -> usize {
    1
}

fn default_fifty() -> usize {
    50
}

#[derive(Deserialize, Default)]
struct RealizedSummaryQuery {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize)]
struct CacheClearBody {
    #[serde(default)]
    confirm: bool,
}

#[derive(Deserialize)]
struct WatchlistNameBody {
    name: String,
}

#[derive(Deserialize)]
struct WatchlistItemCreateBody {
    code: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    #[serde(default)]
    note: String,
}

fn default_tw() -> String {
    "TW".to_string()
}

fn default_stk() -> String {
    "STK".to_string()
}

#[derive(Deserialize, Default)]
struct WatchlistItemDeleteQuery {
    region: Option<String>,
    security_type: Option<String>,
}

#[derive(Deserialize)]
struct SnapshotTargetBody {
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default = "default_stk")]
    security_type: String,
    code: String,
}

#[derive(Deserialize, Default)]
struct SnapshotRefreshBody {
    #[serde(default)]
    items: Vec<SnapshotTargetBody>,
    watchlist_id: Option<i64>,
}

#[derive(Deserialize)]
struct ScannerQuery {
    #[serde(default = "default_amount_rank")]
    scanner_type: String,
    #[serde(default)]
    date: String,
    #[serde(default = "default_fifty_u32")]
    count: u32,
    ascending: Option<bool>,
    #[serde(default = "default_true")]
    descending: bool,
    #[serde(default)]
    refresh: bool,
}

fn default_amount_rank() -> String {
    "AmountRank".to_string()
}

fn default_fifty_u32() -> u32 {
    50
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct DailyQuotesReqQuery {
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
    #[serde(default = "default_hundred")]
    limit: usize,
    #[serde(default)]
    refresh: bool,
}

fn default_amount_desc() -> String {
    "amount_desc".to_string()
}

fn default_hundred() -> usize {
    100
}

#[derive(Deserialize)]
struct ContractSearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    security_type: String,
    #[serde(default = "default_fifty")]
    limit: usize,
}

#[derive(Deserialize, Default)]
struct ContractInfoQuery {
    #[serde(default)]
    security_type: String,
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize)]
struct KBarReqQuery {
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
    #[serde(default = "default_five_hundred")]
    limit: usize,
    #[serde(default)]
    refresh: bool,
}

fn default_1d() -> String {
    "1d".to_string()
}

fn default_five_hundred() -> usize {
    500
}

#[derive(Deserialize)]
struct TicksReqQuery {
    code: String,
    #[serde(default = "default_tw")]
    region: String,
    #[serde(default)]
    date: String,
    last_cnt: Option<i32>,
    #[serde(default)]
    time_start: String,
    #[serde(default)]
    time_end: String,
}

#[derive(Deserialize, Default)]
struct CreditCodesQuery {
    #[serde(default)]
    codes: String,
}

#[derive(Deserialize, Default)]
struct CreditRefreshBody {
    #[serde(default)]
    codes: Vec<String>,
}

#[derive(Deserialize)]
struct SqlQueryBody {
    sql: String,
    #[serde(default = "default_five_hundred")]
    limit: usize,
}

// =============================================================================
// 8.1 System Health, Meta, Quota & Sync Jobs
// =============================================================================

async fn get_health(State(state): State<AppState>) -> Response {
    let storage = state.storage.clone();
    let meta = run_blocking(move || storage.get_meta().unwrap_or_default())
        .await
        .unwrap_or_default();
    let has_creds = has_shioaji_credentials();
    let signed = meta
        .get("signed")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"));
    Json(json!({
        "status": "ok",
        "duckdb_version": state.duckdb_version,
        "shioaji_version": state.shioaji.detected_version(),
        "db_path": state.db_path.display().to_string(),
        "read_only": true,
        "signed": signed,
        "connected": state.stream_hub.is_connected(),
        "offline_mode": !has_creds,
        "has_credentials": has_creds,
        "active_subscriptions": state.stream_hub.active_subscription_count(),
    }))
    .into_response()
}

async fn get_meta(State(state): State<AppState>) -> Response {
    let storage = state.storage.clone();
    let stats_res = match run_blocking(move || storage.get_cache_stats()).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let stats = match stats_res {
        Ok(s) => s,
        Err(e) => return storage_err(e),
    };
    let usage = state.sync_service.get_usage_status(false).await;
    let mut val = serde_json::to_value(stats).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("usage_mb".into(), usage["usage_mb"].clone());
        obj.insert("usage_limit_mb".into(), usage["usage_limit_mb"].clone());
        obj.insert("remaining_mb".into(), usage["remaining_mb"].clone());
        obj.insert("connections".into(), usage["connections"].clone());
        obj.insert("quota_warning".into(), usage["quota_warning"].clone());
        obj.insert("market_session".into(), json!(get_market_sessions()));
        obj.insert("read_only".into(), json!(true));
        obj.insert("offline_mode".into(), json!(!has_shioaji_credentials()));
    }
    Json(val).into_response()
}

async fn get_usage(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    Json(state.sync_service.get_usage_status(q.refresh).await).into_response()
}

async fn start_sync_job(
    State(state): State<AppState>,
    Json(req): Json<SyncRequestParams>,
) -> Response {
    let job_id = state.sync_jobs.start_job(req);
    Json(json!({ "job_id": job_id })).into_response()
}

async fn get_sync_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Response {
    match state.sync_jobs.get_job(&job_id) {
        Some(st) => Json(st).into_response(),
        None => error_response(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            &format!("找不到同步工作：{job_id}"),
        ),
    }
}

async fn cancel_sync_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Response {
    if state.sync_jobs.cancel_job(&job_id) {
        Json(json!({ "cancelled": true, "job_id": job_id })).into_response()
    } else {
        error_response(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            &format!("找不到同步工作：{job_id}"),
        )
    }
}

async fn stream_sync_job_events(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Response {
    let Some((history, rx)) = state.sync_jobs.subscribe(&job_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
            &format!("找不到同步工作：{job_id}"),
        );
    };

    let queue: VecDeque<SyncSseEvent> = history.into();
    let done_in_history = queue
        .iter()
        .any(|e| e.event == "done" || e.event == "error");

    let s = stream::unfold(
        (queue, rx, done_in_history),
        |(mut pending, mut rx, mut finished)| async move {
            if let Some(ev) = pending.pop_front() {
                let is_end = ev.event == "done" || ev.event == "error";
                if is_end {
                    finished = true;
                }
                let sse = Event::default()
                    .event(ev.event)
                    .data(ev.data.to_string());
                return Some((Ok::<Event, Infallible>(sse), (pending, rx, finished)));
            }
            if finished {
                return None;
            }
            loop {
                match tokio::time::timeout(Duration::from_secs(15), rx.recv()).await {
                    Ok(Ok(ev)) => {
                        let is_end = ev.event == "done" || ev.event == "error";
                        let sse = Event::default()
                            .event(ev.event)
                            .data(ev.data.to_string());
                        return Some((Ok(sse), (pending, rx, is_end)));
                    }
                    Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(broadcast::error::RecvError::Closed)) => return None,
                    Err(_) => {
                        let hb = Event::default()
                            .event("heartbeat")
                            .data(json!({ "ts": taipei_iso_now() }).to_string());
                        return Some((Ok(hb), (pending, rx, false)));
                    }
                }
            }
        },
    );

    Sse::new(s)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

async fn clear_cache(
    State(state): State<AppState>,
    Json(req): Json<CacheClearBody>,
) -> Response {
    if !req.confirm {
        return error_response(
            StatusCode::BAD_REQUEST,
            "CONFIRM_REQUIRED",
            "請傳入 confirm=true 以確認清除本地快取",
        );
    }
    let storage = state.storage.clone();
    match run_blocking(move || storage.clear_all_cache()).await {
        Ok(Ok(())) => Json(json!({ "cleared": true })).into_response(),
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
}

// =============================================================================
// 8.2 Tab 1: Overview & Account
// =============================================================================

async fn get_overview_kpis(
    State(state): State<AppState>,
    Query(q): Query<TradeFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_overview_kpis(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_overview_monthly(
    State(state): State<AppState>,
    Query(q): Query<TradeFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_monthly_pnl(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_overview_symbols(
    State(state): State<AppState>,
    Query(q): Query<TradeFilterQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || {
        analytics.get_symbol_ranking(&q.start_date, &q.end_date, &q.keyword, &q.pnl_filter)
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_overview_net_worth(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_net_worth_history()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_account_balance(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_account_balance()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_account_settlements(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_settlements()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_account_trading_limits(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh {
        return Json(state.sync_service.refresh_trading_limits().await).into_response();
    }
    let storage = state.storage.clone();
    let cached = match run_blocking(move || storage.get_latest_trading_limits()).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => return storage_err(e),
        Err(resp) => return resp,
    };
    let in_window = is_tw_trading_limits_window();
    let today = taipei_today().format("%Y-%m-%d").to_string();
    match cached {
        Some(row) => Json(json!({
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
            "stale": row.snapshot_date != today,
            "within_trading_hours": in_window,
            "message": if in_window { "" } else { "僅於交易日 08:30-15:00 更新，顯示最近快取值。" },
        }))
        .into_response(),
        None => Json(json!({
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
        }))
        .into_response(),
    }
}

// =============================================================================
// 8.3 Tab 2 Realized & Tab 3 Positions
// =============================================================================

async fn get_positions(
    State(state): State<AppState>,
    Query(q): Query<KeywordQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_positions_with_details(&q.keyword)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_positions_dca_vs_lot(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_positions_dca_vs_lot()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_realized(
    State(state): State<AppState>,
    Query(q): Query<RealizedListQuery>,
) -> Response {
    let analytics = state.analytics.clone();
    let req = RealizedQuery {
        start_date: q.start_date,
        end_date: q.end_date,
        keyword: q.keyword,
        pnl_filter: q.pnl_filter,
        sort_by: q.sort_by,
        page: q.page,
        page_size: q.page_size,
    };
    match run_blocking(move || analytics.get_realized_trades(&req)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_realized_details(
    State(state): State<AppState>,
    Path(pl_id): Path<i64>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_realized_trade_details(pl_id)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_realized_summary(
    State(state): State<AppState>,
    Query(q): Query<RealizedSummaryQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state
            .sync_service
            .refresh_profit_loss_summary(&q.start_date, &q.end_date)
            .await;
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_realized_summary(&q.start_date, &q.end_date)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

// =============================================================================
// 8.4 Tab 4 Watchlists, Scanners & Daily Quotes
// =============================================================================

async fn list_watchlists(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_watchlists_with_snapshots()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn create_watchlist(
    State(state): State<AppState>,
    Json(req): Json<WatchlistNameBody>,
) -> Response {
    if req.name.trim().is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", "群組名稱不可為空");
    }
    let storage = state.storage.clone();
    match run_blocking(move || storage.create_watchlist(&req.name)).await {
        Ok(Ok(created)) => (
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
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
}

async fn rename_watchlist(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
    Json(req): Json<WatchlistNameBody>,
) -> Response {
    if req.name.trim().is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", "群組名稱不可為空");
    }
    let storage = state.storage.clone();
    match run_blocking(move || storage.rename_watchlist(watchlist_id, &req.name)).await {
        Ok(Ok(updated)) => Json(updated).into_response(),
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
}

async fn delete_watchlist(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
) -> Response {
    let storage = state.storage.clone();
    match run_blocking(move || storage.delete_watchlist(watchlist_id)).await {
        Ok(Ok(true)) => Json(json!({ "deleted": true, "id": watchlist_id })).into_response(),
        Ok(Ok(false)) => error_response(
            StatusCode::NOT_FOUND,
            "WATCHLIST_NOT_FOUND",
            &format!("找不到自選股群組：{watchlist_id}"),
        ),
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
}

async fn add_watchlist_item(
    State(state): State<AppState>,
    Path(watchlist_id): Path<i64>,
    Json(req): Json<WatchlistItemCreateBody>,
) -> Response {
    if req.code.trim().is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", "標的代碼不可為空");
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
        Ok(Ok(item)) => (StatusCode::CREATED, Json(item)).into_response(),
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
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
        Ok(Ok(removed)) => {
            Json(json!({ "deleted": removed > 0, "removed_count": removed })).into_response()
        }
        Ok(Err(e)) => storage_err(e),
        Err(resp) => resp,
    }
}

async fn refresh_snapshots(
    State(state): State<AppState>,
    Json(req): Json<SnapshotRefreshBody>,
) -> Response {
    let mut targets: Vec<(String, String, String)> = req
        .items
        .into_iter()
        .map(|t| (t.region, t.security_type, t.code))
        .collect();
    if let Some(wl_id) = req.watchlist_id {
        if let Ok(items) = state.storage.list_watchlist_items(wl_id) {
            for item in items {
                targets.push((item.region, item.security_type, item.code));
            }
        }
    }
    if targets.is_empty() {
        if let Ok(wls) = state.storage.list_watchlists() {
            for wl in wls {
                if let Ok(items) = state.storage.list_watchlist_items(wl.id) {
                    for item in items {
                        targets.push((item.region, item.security_type, item.code));
                    }
                }
            }
        }
    }
    match state.sync_service.refresh_snapshots(&targets).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => shioaji_err(e),
    }
}

async fn get_market_scanners(
    State(state): State<AppState>,
    Query(q): Query<ScannerQuery>,
) -> Response {
    let eff_descending = q.ascending.map(|a| !a).unwrap_or(q.descending);
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state
            .sync_service
            .refresh_scanners(&q.scanner_type, &q.date, q.count, eff_descending)
            .await;
    }
    let analytics = state.analytics.clone();
    let count = q.count as usize;
    match run_blocking(move || analytics.get_scanners(&q.scanner_type, &q.date, count)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_market_daily_quotes(
    State(state): State<AppState>,
    Query(q): Query<DailyQuotesReqQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state.sync_service.refresh_daily_quotes(&q.date).await;
    }
    let analytics = state.analytics.clone();
    let req = DailyQuotesQuery {
        date: q.date,
        keyword: q.keyword,
        min_amount: q.min_amount,
        min_amplitude: q.min_amplitude,
        sort_by: q.sort_by,
        limit: q.limit,
    };
    match run_blocking(move || analytics.get_daily_quotes(&req)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

// =============================================================================
// 8.5 Tab 5 Contracts Search / Info, K-Bars & Historical Ticks
// =============================================================================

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
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_contract_info(
    State(state): State<AppState>,
    Path((region, code)): Path<(String, String)>,
    Query(q): Query<ContractInfoQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state
            .sync_service
            .refresh_contract_info(&region, &code, &q.security_type)
            .await;
    }
    let analytics = state.analytics.clone();
    let (r1, c1, s1) = (region.clone(), code.clone(), q.security_type.clone());
    let mut info = match run_blocking(move || analytics.get_contract_info(&r1, &c1, &s1)).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return analytics_err(e),
        Err(resp) => return resp,
    };

    if info.is_none()
        && !q.refresh
        && state.shioaji.is_online_capable()
        && state
            .sync_service
            .refresh_contract_info(&region, &code, &q.security_type)
            .await
    {
        let analytics = state.analytics.clone();
        let (r2, c2, s2) = (region.clone(), code.clone(), q.security_type.clone());
        if let Ok(Ok(v)) = run_blocking(move || analytics.get_contract_info(&r2, &c2, &s2)).await {
            info = v;
        }
    }

    match info {
        Some(v) => Json(v).into_response(),
        None => error_response(
            StatusCode::NOT_FOUND,
            "CONTRACT_NOT_FOUND",
            &format!("找不到商品資料：{}/{}", region.to_uppercase(), code.to_uppercase()),
        ),
    }
}

async fn get_market_kbars(
    State(state): State<AppState>,
    Query(q): Query<KBarReqQuery>,
) -> Response {
    let query = KBarQuery {
        code: q.code.clone(),
        region: q.region.clone(),
        start: q.start.clone(),
        end: q.end.clone(),
        interval: q.interval.clone(),
        limit: q.limit,
    };
    let analytics = state.analytics.clone();
    let q_clone = query.clone();
    let mut bars = match run_blocking(move || analytics.get_kbars_resampled(&q_clone)).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return analytics_err(e),
        Err(resp) => return resp,
    };

    if (q.refresh || bars.is_empty()) && state.shioaji.is_online_capable() {
        let _ = state
            .sync_service
            .fetch_and_cache_kbars(&q.region, &q.code, &q.start, &q.end, &q.security_type)
            .await;
        let analytics = state.analytics.clone();
        if let Ok(Ok(v)) = run_blocking(move || analytics.get_kbars_resampled(&query)).await {
            bars = v;
        }
    }
    Json(bars).into_response()
}

async fn get_market_ticks(
    State(state): State<AppState>,
    Query(q): Query<TicksReqQuery>,
) -> Response {
    match state
        .sync_service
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
        Ok(v) => Json(v).into_response(),
        Err(e) => shioaji_err(e),
    }
}

// =============================================================================
// 8.6 Tab 6 Risk & Chips + Index Components
// =============================================================================

async fn get_index_components(
    State(state): State<AppState>,
    Path(index_code): Path<String>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state
            .sync_service
            .refresh_index_components(&index_code)
            .await;
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_index_components(&index_code)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_risk_radar(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_risk_radar()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_risk_punish(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state.sync_service.refresh_punish().await;
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_punish_list()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_risk_notice(
    State(state): State<AppState>,
    Query(q): Query<RefreshQuery>,
) -> Response {
    if q.refresh && state.shioaji.is_online_capable() {
        let _ = state.sync_service.refresh_notice().await;
    }
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_notice_list()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn get_risk_credit(
    State(state): State<AppState>,
    Query(q): Query<CreditCodesQuery>,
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
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn refresh_risk_credit(
    State(state): State<AppState>,
    Json(req): Json<CreditRefreshBody>,
) -> Response {
    let codes = if req.codes.is_empty() {
        state
            .storage
            .get_tracked_tw_stock_codes()
            .unwrap_or_default()
    } else {
        req.codes
    };

    if !state.shioaji.is_online_capable() {
        let analytics = state.analytics.clone();
        let codes_clone = codes.clone();
        let items = run_blocking(move || analytics.get_credit_list(Some(&codes_clone)))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        return Json(json!({
            "offline": true,
            "credit_count": 0,
            "short_source_count": 0,
            "items": items,
        }))
        .into_response();
    }

    match state.sync_service.refresh_credit(&codes).await {
        Ok((c_cnt, s_cnt)) => {
            let analytics = state.analytics.clone();
            let codes_clone = codes.clone();
            let items = run_blocking(move || analytics.get_credit_list(Some(&codes_clone)))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            Json(json!({
                "offline": false,
                "credit_count": c_cnt,
                "short_source_count": s_cnt,
                "items": items,
            }))
            .into_response()
        }
        Err(e) => shioaji_err(e),
    }
}

// =============================================================================
// 8.7 Tab 7 Zero-Quota SSE Stream
// =============================================================================

async fn get_stream_subscriptions(State(state): State<AppState>) -> Response {
    Json(state.stream_hub.get_state()).into_response()
}

async fn set_stream_subscriptions(
    State(state): State<AppState>,
    Json(req): Json<StreamSubscriptionReq>,
) -> Response {
    match state.stream_hub.apply_subscriptions(&req).await {
        Ok(v) => Json(v).into_response(),
        Err((status, msg)) => error_response(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            "SUBSCRIPTION_LIMIT_EXCEEDED",
            &msg,
        ),
    }
}

async fn clear_stream_subscriptions(State(state): State<AppState>) -> Response {
    state.stream_hub.unsubscribe_all().await;
    Json(state.stream_hub.get_state()).into_response()
}

fn build_market_sse_stream(
    hub: QuoteStreamHub,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + 'static {
    let initial = hub.get_state();
    let rx = hub.subscribe_events();
    let mut initial_events = VecDeque::new();
    initial_events.push_back(
        Event::default()
            .event("connected")
            .data(initial.to_string()),
    );
    if initial
        .get("offline_mode")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        initial_events.push_back(
            Event::default()
                .event("status")
                .data(
                    json!({
                        "connected": false,
                        "offline_mode": true,
                        "message": "離線待命（未設定 Shioaji 唯讀金鑰或缺少 shioaji.exe）",
                    })
                    .to_string(),
                ),
        );
    }

    stream::unfold((initial_events, rx), |(mut pending, mut rx)| async move {
        if let Some(ev) = pending.pop_front() {
            return Some((Ok(ev), (pending, rx)));
        }
        loop {
            match tokio::time::timeout(Duration::from_secs(15), rx.recv()).await {
                Ok(Ok(ev)) => {
                    let sse = Event::default()
                        .event(ev.event)
                        .data(ev.data.to_string());
                    return Some((Ok(sse), (pending, rx)));
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => return None,
                Err(_) => {
                    let hb = Event::default()
                        .event("heartbeat")
                        .data(json!({ "ts": taipei_iso_now() }).to_string());
                    return Some((Ok(hb), (pending, rx)));
                }
            }
        }
    })
}

async fn stream_events(State(state): State<AppState>) -> Response {
    Sse::new(build_market_sse_stream(state.stream_hub.clone()))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

async fn stream_quotes(State(state): State<AppState>) -> Response {
    Sse::new(build_market_sse_stream(state.stream_hub.clone()))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

// =============================================================================
// 8.8 Tab 8 DuckDB SQL Studio
// =============================================================================

async fn get_sql_presets(State(state): State<AppState>) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.get_sql_presets_and_schema()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}

async fn run_sql_query(
    State(state): State<AppState>,
    Json(req): Json<SqlQueryBody>,
) -> Response {
    let analytics = state.analytics.clone();
    match run_blocking(move || analytics.run_custom_sql(&req.sql, req.limit)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => analytics_err(e),
        Err(resp) => resp,
    }
}
