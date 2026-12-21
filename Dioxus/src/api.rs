//! Typed async HTTP + SSE client matching every endpoint in `docs/multi_framework_plan.md`.
//!
//! Strictly read-only (no order placement / trading endpoints) and strictly ZERO win-rate fields.

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::Client;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct ApiClient {
    base_url: String,
    token: String,
    http: Client,
}

impl PartialEq for ApiClient {
    fn eq(&self, other: &Self) -> bool {
        self.base_url == other.base_url && self.token == other.token
    }
}

impl ApiClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let token = token.into();
        let mut headers = HeaderMap::new();
        if !token.is_empty() {
            if let Ok(hv) = HeaderValue::from_str(&token) {
                headers.insert("X-Dahow-Token", hv);
            }
        }
        let http = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            base_url,
            token,
            http,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    async fn get_json_value(&self, path: &str, query: &[(&str, String)]) -> Result<Value, String> {
        let req = self.http.get(self.url(path)).query(query);
        let resp = req
            .send()
            .await
            .map_err(|e| format!("無法連線本機後端 ({path}): {e}"))?;
        parse_response_value(resp).await
    }

    async fn post_json_value<B: Serialize>(&self, path: &str, body: &B) -> Result<Value, String> {
        let resp = self
            .http
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .map_err(|e| format!("POST {path} 失敗: {e}"))?;
        parse_response_value(resp).await
    }

    async fn delete_json_value(&self, path: &str) -> Result<Value, String> {
        let resp = self
            .http
            .delete(self.url(path))
            .send()
            .await
            .map_err(|e| format!("DELETE {path} 失敗: {e}"))?;
        parse_response_value(resp).await
    }

    // =========================================================================
    // 8.1 System Health, Meta, Quota & Sync Jobs
    // =========================================================================

    pub async fn health(&self) -> Result<HealthResponse, String> {
        let v = self.get_json_value("/api/health", &[]).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/health 失敗: {e}"))
    }

    pub async fn meta(&self) -> Result<MetaResponse, String> {
        let v = self.get_json_value("/api/meta", &[]).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/meta 失敗: {e}"))
    }

    pub async fn start_sync_job(&self, req: &SyncJobRequest) -> Result<SyncJobStartResponse, String> {
        let v = self.post_json_value("/api/sync/jobs", req).await?;
        serde_json::from_value(v).map_err(|e| format!("解析啟動同步回應失敗: {e}"))
    }

    pub async fn cancel_sync_job(&self, job_id: &str) -> Result<bool, String> {
        let path = format!("/api/sync/jobs/{job_id}");
        let v = self.delete_json_value(&path).await?;
        Ok(v.get("cancelled").and_then(Value::as_bool).unwrap_or(true))
    }

    pub async fn clear_cache(&self) -> Result<bool, String> {
        let v = self
            .post_json_value("/api/cache/clear", &json!({ "confirm": true }))
            .await?;
        Ok(v.get("cleared").and_then(Value::as_bool).unwrap_or(true))
    }

    /// Stream SSE progress events for a sync job.
    pub async fn stream_sync_job<F>(
        &self,
        job_id: &str,
        mut on_event: F,
    ) -> Result<(), String>
    where
        F: FnMut(SseFrame) -> bool,
    {
        let mut url = self.url(&format!("/api/sync/jobs/{job_id}/events"));
        if !self.token.is_empty() {
            url.push_str(&format!("?token={}", self.token));
        }
        stream_sse(&self.http, &url, &mut on_event).await
    }

    // =========================================================================
    // 8.2 Tab 1: Overview & Account Snapshots / Settlements / Trading Limits
    // =========================================================================

    pub async fn overview_kpis(&self, f: &TradeFilter) -> Result<OverviewKpis, String> {
        let v = self.get_json_value("/api/overview/kpis", &f.to_query()).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/overview/kpis 失敗: {e}"))
    }

    pub async fn overview_monthly(&self, f: &TradeFilter) -> Result<Vec<MonthlyPnlItem>, String> {
        let v = self
            .get_json_value("/api/overview/monthly", &f.to_query())
            .await?;
        parse_list(v, &["items", "months", "data"])
    }

    pub async fn overview_symbols(&self, f: &TradeFilter) -> Result<Vec<SymbolPnlItem>, String> {
        let v = self
            .get_json_value("/api/overview/symbols", &f.to_query())
            .await?;
        parse_list(v, &["items", "symbols", "data"])
    }

    pub async fn overview_net_worth(&self) -> Result<Vec<NetWorthPoint>, String> {
        let v = self.get_json_value("/api/overview/net-worth", &[]).await?;
        parse_list(v, &["items", "points", "data"])
    }

    pub async fn account_settlements(&self) -> Result<Vec<SettlementItem>, String> {
        let v = self
            .get_json_value("/api/account/settlements", &[])
            .await?;
        parse_list(v, &["settlements", "items", "data"])
    }

    pub async fn account_trading_limits(&self) -> Result<TradingLimitsResponse, String> {
        let v = self
            .get_json_value("/api/account/trading-limits", &[])
            .await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/account/trading-limits 失敗: {e}"))
    }

    // =========================================================================
    // 8.3 Tab 2 Realized & Tab 3 Positions
    // =========================================================================

    pub async fn positions(&self, keyword: &str) -> Result<PositionsResponse, String> {
        let mut q = Vec::new();
        if !keyword.trim().is_empty() {
            q.push(("keyword", keyword.trim().to_string()));
        }
        let v = self.get_json_value("/api/positions", &q).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/positions 失敗: {e}"))
    }

    pub async fn positions_dca_vs_lot(&self) -> Result<Vec<DcaVsLotItem>, String> {
        let v = self
            .get_json_value("/api/positions/dca-vs-lot", &[])
            .await?;
        parse_list(v, &["items", "rows", "data"])
    }

    pub async fn realized_list(
        &self,
        f: &TradeFilter,
        sort_by: &str,
        page: u32,
        page_size: u32,
    ) -> Result<RealizedListResponse, String> {
        let mut q = f.to_query();
        q.push(("sort_by", sort_by.to_string()));
        q.push(("page", page.to_string()));
        q.push(("page_size", page_size.to_string()));
        let v = self.get_json_value("/api/realized", &q).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/realized 失敗: {e}"))
    }

    pub async fn realized_details(&self, pl_id: &str) -> Result<Vec<RealizedDetailItem>, String> {
        let path = format!("/api/realized/{pl_id}/details");
        let v = self.get_json_value(&path, &[]).await?;
        parse_list(v, &["details", "items", "data"])
    }

    pub async fn realized_summary(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<RealizedSummaryResponse, String> {
        let mut q = Vec::new();
        if !start_date.is_empty() {
            q.push(("start_date", start_date.to_string()));
        }
        if !end_date.is_empty() {
            q.push(("end_date", end_date.to_string()));
        }
        let v = self.get_json_value("/api/realized/summary", &q).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/realized/summary 失敗: {e}"))
    }

    // =========================================================================
    // 8.4 Tab 4 Watchlists, Scanners & Daily Quotes
    // =========================================================================

    pub async fn watchlists(&self) -> Result<Vec<WatchlistGroup>, String> {
        let v = self.get_json_value("/api/watchlists", &[]).await?;
        parse_list(v, &["watchlists", "items", "data"])
    }

    pub async fn create_watchlist(&self, name: &str) -> Result<Value, String> {
        self.post_json_value("/api/watchlists", &json!({ "name": name }))
            .await
    }

    pub async fn delete_watchlist(&self, id: i64) -> Result<Value, String> {
        self.delete_json_value(&format!("/api/watchlists/{id}")).await
    }

    pub async fn add_watchlist_item(
        &self,
        watchlist_id: i64,
        region: &str,
        security_type: &str,
        code: &str,
    ) -> Result<Value, String> {
        self.post_json_value(
            &format!("/api/watchlists/{watchlist_id}/items"),
            &json!({
                "region": region,
                "security_type": security_type,
                "code": code.trim().to_uppercase(),
            }),
        )
        .await
    }

    pub async fn remove_watchlist_item(&self, watchlist_id: i64, code: &str) -> Result<Value, String> {
        self.delete_json_value(&format!("/api/watchlists/{watchlist_id}/items/{code}"))
            .await
    }

    pub async fn refresh_snapshots(
        &self,
        items: &[SnapshotTarget],
    ) -> Result<Vec<MarketSnapshot>, String> {
        let v = self
            .post_json_value("/api/market/snapshots/refresh", &json!({ "items": items }))
            .await?;
        parse_list(v, &["snapshots", "items", "data"])
    }

    pub async fn scanners(
        &self,
        scanner_type: &str,
        date: &str,
        count: u32,
        descending: bool,
        refresh: bool,
    ) -> Result<Vec<ScannerItem>, String> {
        // Per Shioaji gotcha: ascending=true sorts descending.
        let mut q = vec![
            ("scanner_type", scanner_type.to_string()),
            ("count", count.to_string()),
            ("ascending", descending.to_string()),
            ("refresh", refresh.to_string()),
        ];
        if !date.trim().is_empty() {
            q.push(("date", date.trim().to_string()));
        }
        let v = self.get_json_value("/api/market/scanners", &q).await?;
        parse_list(v, &["items", "scanners", "data"])
    }

    pub async fn daily_quotes(
        &self,
        date: &str,
        min_amount: Option<f64>,
        min_amplitude: Option<f64>,
        sort_by: &str,
        limit: u32,
    ) -> Result<Vec<DailyQuoteItem>, String> {
        let mut q = vec![
            ("sort_by", sort_by.to_string()),
            ("limit", limit.to_string()),
        ];
        if !date.trim().is_empty() {
            q.push(("date", date.trim().to_string()));
        }
        if let Some(a) = min_amount {
            q.push(("min_amount", a.to_string()));
        }
        if let Some(amp) = min_amplitude {
            q.push(("min_amplitude", amp.to_string()));
        }
        let v = self.get_json_value("/api/market/daily-quotes", &q).await?;
        parse_list(v, &["items", "quotes", "data"])
    }

    // =========================================================================
    // 8.5 Tab 5 Contracts Search / Info, K-Bars & Historical Ticks
    // =========================================================================

    pub async fn search_contracts(
        &self,
        q_str: &str,
        region: &str,
        limit: u32,
    ) -> Result<Vec<ContractCatalogItem>, String> {
        let mut q = vec![("q", q_str.to_string()), ("limit", limit.to_string())];
        if !region.is_empty() && region != "ALL" {
            q.push(("region", region.to_string()));
        }
        let v = self.get_json_value("/api/contracts/search", &q).await?;
        parse_list(v, &["items", "contracts", "data"])
    }

    pub async fn contract_info(
        &self,
        region: &str,
        code: &str,
    ) -> Result<ContractInfoResponse, String> {
        let path = format!("/api/contracts/{region}/{code}/info");
        let v = self.get_json_value(&path, &[]).await?;
        serde_json::from_value(v).map_err(|e| format!("解析合約規格失敗: {e}"))
    }

    pub async fn kbars(
        &self,
        region: &str,
        code: &str,
        start: &str,
        end: &str,
        interval: &str,
    ) -> Result<Vec<KbarPoint>, String> {
        let mut q = vec![
            ("region", region.to_string()),
            ("code", code.to_string()),
            ("interval", interval.to_string()),
        ];
        if !start.trim().is_empty() {
            q.push(("start", start.trim().to_string()));
        }
        if !end.trim().is_empty() {
            q.push(("end", end.trim().to_string()));
        }
        let v = self.get_json_value("/api/market/kbars", &q).await?;
        parse_list(v, &["items", "kbars", "bars", "data"])
    }

    pub async fn ticks(
        &self,
        region: &str,
        code: &str,
        date: &str,
    ) -> Result<Vec<TickItem>, String> {
        let mut q = vec![
            ("region", region.to_string()),
            ("code", code.to_string()),
        ];
        if !date.trim().is_empty() {
            q.push(("date", date.trim().to_string()));
        }
        let v = self.get_json_value("/api/market/ticks", &q).await?;
        parse_list(v, &["items", "ticks", "data"])
    }

    // =========================================================================
    // 8.6 Tab 6 Risk & Chips + Index Components
    // =========================================================================

    pub async fn index_components(
        &self,
        index_code: &str,
        refresh: bool,
    ) -> Result<IndexComponentsResponse, String> {
        let path = format!("/api/market/index-components/{index_code}");
        let v = self
            .get_json_value(&path, &[("refresh", refresh.to_string())])
            .await?;
        serde_json::from_value(v).map_err(|e| format!("解析大盤結構失敗: {e}"))
    }

    pub async fn risk_radar(&self) -> Result<Vec<RiskRadarItem>, String> {
        let v = self.get_json_value("/api/risk/radar", &[]).await?;
        parse_list(v, &["items", "radar", "data"])
    }

    pub async fn risk_punish(&self, refresh: bool) -> Result<Vec<PunishItem>, String> {
        let v = self
            .get_json_value("/api/risk/punish", &[("refresh", refresh.to_string())])
            .await?;
        parse_list(v, &["items", "punish", "data"])
    }

    pub async fn risk_notice(&self, refresh: bool) -> Result<Vec<NoticeItem>, String> {
        let v = self
            .get_json_value("/api/risk/notice", &[("refresh", refresh.to_string())])
            .await?;
        parse_list(v, &["items", "notice", "data"])
    }

    pub async fn refresh_credit(&self, codes: &[String]) -> Result<CreditRefreshResponse, String> {
        let v = self
            .post_json_value("/api/risk/credit/refresh", &json!({ "codes": codes }))
            .await?;
        serde_json::from_value(v).map_err(|e| format!("解析資券更新回應失敗: {e}"))
    }

    // =========================================================================
    // 8.7 Tab 7 Real-Time Zero-Quota SSE Stream
    // =========================================================================

    pub async fn update_stream_subscriptions(
        &self,
        req: &StreamSubscriptionRequest,
    ) -> Result<Value, String> {
        self.post_json_value("/api/stream/subscriptions", req).await
    }

    pub async fn stream_market_events<F>(&self, mut on_event: F) -> Result<(), String>
    where
        F: FnMut(SseFrame) -> bool,
    {
        let mut url = self.url("/api/stream/events");
        if !self.token.is_empty() {
            url.push_str(&format!("?token={}", self.token));
        }
        stream_sse(&self.http, &url, &mut on_event).await
    }

    // =========================================================================
    // 8.7 Tab 8 DuckDB SQL Studio (Read-Only, Zero Win-Rate)
    // =========================================================================

    pub async fn sql_presets(&self) -> Result<SqlPresetsResponse, String> {
        let v = self.get_json_value("/api/sql/presets", &[]).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/sql/presets 失敗: {e}"))
    }

    pub async fn sql_query(&self, sql: &str, limit: u32) -> Result<SqlQueryResponse, String> {
        let v = self
            .post_json_value("/api/sql/query", &json!({ "sql": sql, "limit": limit }))
            .await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/sql/query 失敗: {e}"))
    }
}

// =============================================================================
// SSE Client Helper (Zero extra crate dependencies)
// =============================================================================

#[derive(Debug, Clone)]
pub struct SseFrame {
    pub event: String,
    pub data: String,
}

async fn stream_sse<F>(client: &Client, url: &str, on_event: &mut F) -> Result<(), String>
where
    F: FnMut(SseFrame) -> bool,
{
    let resp = client
        .get(url)
        .header("Accept", "text/event-stream")
        .timeout(Duration::from_secs(3600))
        .send()
        .await
        .map_err(|e| format!("SSE 連線失敗: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("SSE HTTP {status}: {body}"));
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut event_name = String::new();
    let mut data_lines: Vec<String> = Vec::new();

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("SSE 串流中斷: {e}"))?;
        let text = String::from_utf8_lossy(&chunk);
        buffer.push_str(&text);

        while let Some(pos) = buffer.find('\n') {
            let raw_line = buffer[..pos].trim_end_matches('\r').to_string();
            buffer.drain(..=pos);

            if raw_line.is_empty() {
                if !data_lines.is_empty() || !event_name.is_empty() {
                    let frame = SseFrame {
                        event: if event_name.is_empty() {
                            "message".to_string()
                        } else {
                            std::mem::take(&mut event_name)
                        },
                        data: data_lines.join("\n"),
                    };
                    data_lines.clear();
                    if !on_event(frame) {
                        return Ok(());
                    }
                }
            } else if raw_line.starts_with(':') {
                // SSE heartbeat/comment line — ignore
            } else if let Some(rest) = raw_line.strip_prefix("event:") {
                event_name = rest.trim().to_string();
            } else if let Some(rest) = raw_line.strip_prefix("data:") {
                let payload = rest.strip_prefix(' ').unwrap_or(rest);
                data_lines.push(payload.to_string());
            }
        }
    }
    Ok(())
}

// =============================================================================
// JSON Response Helpers
// =============================================================================

async fn parse_response_value(resp: reqwest::Response) -> Result<Value, String> {
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("讀取回應內文失敗: {e}"))?;
    if !status.is_success() {
        if let Ok(v) = serde_json::from_str::<Value>(&body) {
            if let Some(msg) = v
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
            {
                return Err(format!("HTTP {status}: {msg}"));
            }
            if let Some(detail) = v.get("detail").and_then(Value::as_str) {
                return Err(format!("HTTP {status}: {detail}"));
            }
        }
        return Err(format!("HTTP {status}: {body}"));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&body).map_err(|e| format!("JSON 解析失敗: {e}"))
}

fn parse_list<T: DeserializeOwned>(value: Value, keys: &[&str]) -> Result<Vec<T>, String> {
    if value.is_array() {
        return serde_json::from_value(value).map_err(|e| format!("解析陣列資料失敗: {e}"));
    }
    for key in keys {
        if let Some(arr) = value.get(*key) {
            if arr.is_array() {
                return serde_json::from_value(arr.clone())
                    .map_err(|e| format!("解析欄位 {key} 失敗: {e}"));
            }
        }
    }
    Ok(Vec::new())
}

// =============================================================================
// Typed API Models (Strict: NO win_rate anywhere!)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradeFilter {
    pub start_date: String,
    pub end_date: String,
    pub keyword: String,
    pub pnl_filter: String, // "all" | "win" | "loss"
}

impl TradeFilter {
    pub fn to_query(&self) -> Vec<(&'static str, String)> {
        let mut q = Vec::new();
        if !self.start_date.trim().is_empty() {
            q.push(("start_date", self.start_date.trim().to_string()));
        }
        if !self.end_date.trim().is_empty() {
            q.push(("end_date", self.end_date.trim().to_string()));
        }
        if !self.keyword.trim().is_empty() {
            q.push(("keyword", self.keyword.trim().to_string()));
        }
        if !self.pnl_filter.is_empty() && self.pnl_filter != "all" {
            q.push(("pnl_filter", self.pnl_filter.clone()));
        }
        q
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct HealthResponse {
    pub status: String,
    pub duckdb_version: String,
    pub shioaji_version: String,
    pub db_path: String,
    pub read_only: bool,
    pub signed: bool,
    pub connected: bool,
    pub active_subscriptions: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MarketSessionInfo {
    pub tw: String,
    pub us: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CacheStats {
    pub profit_loss_count: i64,
    pub positions_count: i64,
    pub contracts_count: i64,
    pub daily_quotes_count: i64,
    pub kbars_count: i64,
    pub last_sync_at: String,
    pub acc_balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MetaResponse {
    pub cache_stats: CacheStats,
    pub usage_mb: f64,
    pub usage_limit_mb: f64,
    pub connections: i64,
    pub market_session: MarketSessionInfo,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncJobRequest {
    pub begin_date: String,
    pub end_date: String,
    pub fetch_details: bool,
    pub force: bool,
    pub scopes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SyncJobStartResponse {
    pub job_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SyncProgressPayload {
    pub message: String,
    pub fraction: f64,
}

/// Overview KPIs — strictly NO win-rate field!
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OverviewKpis {
    pub trade_count: i64,
    pub symbol_count: i64,
    pub total_pnl: f64,
    pub total_cost: f64,
    pub total_return_pct: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub profit_factor: Option<f64>,
    pub avg_win: Option<f64>,
    pub avg_loss: Option<f64>,
    pub total_fee: f64,
    pub total_tax: f64,
    pub avg_holding_days: Option<f64>,
    pub pos_count: i64,
    pub pos_total_cost: f64,
    pub pos_market_value: f64,
    pub pos_unrealized_pnl: f64,
    pub pos_ex_dividends: f64,
    pub acc_balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct MonthlyPnlItem {
    pub month: String,
    pub trades: i64,
    pub shares: i64,
    pub buy_cost: f64,
    pub sell_amount: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub cum_pnl: f64,
    pub fees_and_tax: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SymbolPnlItem {
    pub code: String,
    pub name: String,
    pub trades: i64,
    pub shares: i64,
    pub buy_cost: f64,
    pub sell_amount: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub avg_holding_days: Option<f64>,
    pub fees_and_tax: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NetWorthPoint {
    pub snapshot_date: String,
    pub acc_balance: f64,
    pub total_cost: f64,
    pub total_market_value: f64,
    pub total_unrealized_pnl: f64,
    pub total_ex_dividends: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SettlementItem {
    pub t_day: i32,
    pub date: String,
    pub amount: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TradingLimitsResponse {
    pub trading_limit: i64,
    pub trading_used: i64,
    pub trading_available: i64,
    pub margin_limit: i64,
    pub margin_used: i64,
    pub margin_available: i64,
    pub short_limit: i64,
    pub short_used: i64,
    pub short_available: i64,
    pub updated_at: String,
    pub stale: bool,
    pub note: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PositionLotItem {
    pub buy_date: String,
    #[serde(alias = "date")]
    pub date: String,
    pub code: String,
    pub quantity: i64,
    pub cost: f64,
    pub market_value: f64,
    pub avg_buy_price: f64,
    pub pnl: f64,
    pub fee: f64,
    pub ex_dividends: f64,
    pub interest: f64,
    pub cond: String,
    pub dseq: String,
}

impl PositionLotItem {
    pub fn display_date(&self) -> &str {
        if !self.buy_date.is_empty() {
            &self.buy_date
        } else {
            &self.date
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PositionItem {
    pub id: String,
    pub code: String,
    pub name: String,
    pub direction: String,
    pub quantity: i64,
    pub avg_price: f64,
    #[serde(alias = "price")]
    pub price: f64,
    pub last_price: f64,
    pub cost: f64,
    pub market_value: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub ex_dividends: f64,
    pub yd_quantity: i64,
    pub cond: String,
    pub is_punish: bool,
    pub is_notice: bool,
    pub day_trade: String,
    pub lots: Vec<PositionLotItem>,
}

impl PositionItem {
    pub fn display_avg_price(&self) -> f64 {
        if self.avg_price > 0.0 {
            self.avg_price
        } else {
            self.price
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PositionsResponse {
    pub positions: Vec<PositionItem>,
    pub settlements: Vec<SettlementItem>,
    pub acc_balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DcaVsLotItem {
    pub code: String,
    pub name: String,
    pub buy_type: String,
    pub buy_count: i64,
    pub total_shares: i64,
    pub total_cost: f64,
    pub avg_cost: f64,
    pub unrealized_pnl: f64,
    pub ex_dividends: f64,
    pub total_pnl_with_div: f64,
    pub return_pct_with_div: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedItem {
    pub id: String,
    pub date: String,
    pub code: String,
    pub name: String,
    pub quantity: i64,
    pub sell_price: f64,
    #[serde(alias = "price")]
    pub price: f64,
    pub buy_cost: f64,
    pub sell_amount: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub total_fee: f64,
    pub total_tax: f64,
    pub ex_dividend_amt: f64,
    pub holding_days: Option<f64>,
    pub cond: String,
    pub dseq: String,
}

impl RealizedItem {
    pub fn display_sell_price(&self) -> f64 {
        if self.sell_price > 0.0 {
            self.sell_price
        } else {
            self.price
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedListResponse {
    pub total: i64,
    pub items: Vec<RealizedItem>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedDetailItem {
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedSummaryTotal {
    pub entry_amount: f64,
    pub cover_amount: f64,
    pub quantity: i64,
    pub buy_cost: f64,
    pub sell_cost: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedSummarySymbol {
    pub code: String,
    pub name: String,
    pub cond: String,
    pub quantity: i64,
    pub entry_price: f64,
    pub cover_price: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedSummaryResponse {
    pub total: Option<RealizedSummaryTotal>,
    pub by_symbol: Vec<RealizedSummarySymbol>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SnapshotTarget {
    pub region: String,
    pub security_type: String,
    pub code: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MarketSnapshot {
    pub region: String,
    pub security_type: String,
    pub code: String,
    pub exchange: String,
    pub name: String,
    pub trade_date: String,
    pub session: String,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub reference: Option<f64>,
    pub change_price: Option<f64>,
    pub change_rate: Option<f64>,
    pub average_price: Option<f64>,
    pub total_volume: Option<i64>,
    pub total_amount: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub buy_price: Option<f64>,
    pub sell_price: Option<f64>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct WatchlistItem {
    pub region: String,
    pub security_type: String,
    pub code: String,
    pub name: String,
    pub snapshot: Option<MarketSnapshot>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct WatchlistGroup {
    pub id: i64,
    pub name: String,
    pub items: Vec<WatchlistItem>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ScannerItem {
    pub rank_pos: i32,
    pub date: String,
    pub code: String,
    pub name: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub change_price: f64,
    pub price_range: f64,
    pub total_volume: i64,
    pub total_amount: f64,
    pub volume_ratio: f64,
    pub rank_value: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DailyQuoteItem {
    pub trade_date: String,
    pub code: String,
    pub name: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
    pub transactions: i64,
    pub amount: f64,
    pub amplitude_pct: f64,
}

impl DailyQuoteItem {
    pub fn calc_amplitude_pct(&self) -> f64 {
        if self.amplitude_pct.abs() > 0.0001 {
            self.amplitude_pct
        } else if self.open > 0.0 {
            100.0 * (self.high - self.low) / self.open
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ContractCatalogItem {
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
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ContractInfoResponse {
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
    pub margin_unit: Option<i64>,
    pub short_unit: Option<i64>,
    pub short_stock_source: Option<i64>,
    pub disposition_level: i32,
    pub attention_flag: i32,
    pub etf_constituent: bool,
    pub industry_l1: String,
    pub industry_l2: String,
    pub fund_category: String,
    pub fund_sponsor: String,
    pub expense_ratio: Option<f64>,
    pub dividend_frequency: String,
    pub snapshot: Option<MarketSnapshot>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct KbarPoint {
    pub ts: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
    pub amount: f64,
    pub vwap: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TickItem {
    pub ts: String,
    pub close: f64,
    pub volume: i64,
    pub bid_price: f64,
    pub bid_volume: i64,
    pub ask_price: f64,
    pub ask_volume: i64,
    pub tick_type: i32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndustryGroupItem {
    pub category: String,
    pub name: String,
    pub item_count: i32,
    pub equal_weight_pct_chg: f64,
    pub weighted_pct_chg: f64,
    pub points: f64,
    pub reference_weight_ppm: i64,
    pub total_amount: f64,
    pub amount_share_bps: i64,
    pub advance_count: i32,
    pub decline_count: i32,
    pub unchanged_count: i32,
    pub breadth_bps: i64,
}

impl IndustryGroupItem {
    pub fn weight_pct(&self) -> f64 {
        self.reference_weight_ppm as f64 / 10_000.0
    }
    pub fn amount_share_pct(&self) -> f64 {
        self.amount_share_bps as f64 / 100.0
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct IndexComponentEntry {
    pub code: String,
    pub name: String,
    pub category: String,
    pub price: f64,
    pub reference: f64,
    pub price_chg: f64,
    pub pct_chg: f64,
    pub points: f64,
    pub reference_weight_ppm: i64,
    pub total_amount: f64,
    pub amount_share_bps: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct IndexComponentsResponse {
    pub index_code: String,
    pub calculated_at: String,
    pub industries: Vec<IndustryGroupItem>,
    pub top_contributors: Vec<IndexComponentEntry>,
    pub components: Vec<IndexComponentEntry>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RiskRadarItem {
    pub code: String,
    pub name: String,
    pub sources: String,
    pub punish: String,
    pub punish_end_date: String,
    pub notice: String,
    pub margin_unit: Option<i64>,
    pub short_unit: Option<i64>,
    pub short_stock_source: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PunishItem {
    pub code: String,
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    pub interval: String,
    pub unit_limit: Option<f64>,
    pub total_limit: Option<f64>,
    pub description: String,
    pub announced_date: String,
    pub is_held: bool,
    pub is_watched: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NoticeItem {
    pub code: String,
    pub name: String,
    pub announced_date: String,
    pub close: Option<f64>,
    pub reason: String,
    pub is_held: bool,
    pub is_watched: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreditEnquireItem {
    pub code: String,
    pub update_time: String,
    pub system: String,
    pub margin_unit: i64,
    pub short_unit: i64,
    pub margin_loan_ratio: i64,
    pub short_margin_ratio: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ShortStockSourceItem {
    pub code: String,
    pub short_stock_source: i64,
    pub ts: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreditRefreshResponse {
    pub credit_enquires: Vec<CreditEnquireItem>,
    pub short_stock_sources: Vec<ShortStockSourceItem>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StreamSubscriptionRequest {
    pub ticks: Vec<String>,
    pub bidasks: Vec<String>,
    pub odd_lots: Vec<String>,
    pub kbars: Vec<String>,
    pub index_streams: bool,
    pub scanner_signals: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlPresetItem {
    pub key: String,
    pub title: String,
    pub description: String,
    pub sql: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlPresetsResponse {
    pub presets: Vec<SqlPresetItem>,
    pub tables: Vec<String>,
    pub views: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlQueryResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub row_count: usize,
    pub elapsed_ms: f64,
}
