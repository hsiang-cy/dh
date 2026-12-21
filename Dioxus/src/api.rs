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
        parse_meta_response(v)
    }

    pub async fn account_balance(&self) -> Result<AccountBalanceResponse, String> {
        let v = self.get_json_value("/api/account/balance", &[]).await?;
        serde_json::from_value(v).map_err(|e| format!("解析 /api/account/balance 失敗: {e}"))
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
        // Backend abstracts Shioaji's inverted boolean behind `descending`.
        let mut q = vec![
            ("scanner_type", scanner_type.to_string()),
            ("count", count.to_string()),
            ("descending", descending.to_string()),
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

    pub async fn risk_credit(&self, codes: &[String]) -> Result<Vec<CreditRowItem>, String> {
        let mut q = Vec::new();
        if !codes.is_empty() {
            q.push(("codes", codes.join(",")));
        }
        let v = self.get_json_value("/api/risk/credit", &q).await?;
        parse_list(v, &["items", "data"])
    }

    pub async fn refresh_credit(&self, codes: &[String]) -> Result<CreditRefreshResponse, String> {
        let v = self
            .post_json_value("/api/risk/credit/refresh", &json!({ "codes": codes }))
            .await?;
        parse_credit_refresh_response(v)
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

    pub async fn clear_stream_subscriptions(&self) -> Result<Value, String> {
        self.delete_json_value("/api/stream/subscriptions").await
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

/// Deserialize `null` as `T::default()` so nullable DB columns never fail deserialization.
fn de_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Accept JSON string, integer, float, or null as `String` (handles backend integer `id`/`ts`).
fn de_string_or_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => other.to_string(),
    })
}

/// Accept JSON bool or integer (`0`/`1`) or null as `bool` (handles SQLite boolean columns).
fn de_bool_or_int<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => b,
        Some(Value::Number(n)) => n.as_i64().map(|x| x != 0).unwrap_or(false),
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        _ => false,
    })
}

/// Accept JSON float, integer, numeric string (e.g. `"40720"`), or null as `Option<f64>`.
fn de_opt_f64_or_string<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<f64>().ok()
            }
        }
        _ => None,
    })
}

/// Accept backend `short_stock_source` as either integer, `{ "short_stock_source": i64 }` object, or null.
fn de_opt_short_stock_source<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::Object(map)) => map.get("short_stock_source").and_then(Value::as_i64),
        _ => None,
    })
}

/// Accept SQL schema entries as either strings (`"meta"`) or objects (`{ "name": "meta", "columns": [...] }`).
fn de_schema_objects<'de, D>(deserializer: D) -> Result<Vec<SqlSchemaObject>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<Vec<Value>>::deserialize(deserializer)?.unwrap_or_default();
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        match item {
            Value::String(name) => out.push(SqlSchemaObject {
                name,
                columns: Vec::new(),
            }),
            Value::Object(_) => {
                if let Ok(obj) = serde_json::from_value::<SqlSchemaObject>(item) {
                    if !obj.name.is_empty() {
                        out.push(obj);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

pub fn parse_meta_response(v: Value) -> Result<MetaResponse, String> {
    let mut meta: MetaResponse =
        serde_json::from_value(v.clone()).map_err(|e| format!("解析 /api/meta 失敗: {e}"))?;
    // Backend `/api/meta` returns CacheStats fields flat at the top level (no nested `cache_stats`).
    if v.get("cache_stats").is_none() {
        let mut flat_stats: CacheStats = serde_json::from_value(v).unwrap_or_default();
        if flat_stats.acc_balance.is_none() {
            flat_stats.acc_balance = flat_stats.last_balance;
        }
        meta.cache_stats = flat_stats;
    } else if meta.cache_stats.acc_balance.is_none() {
        meta.cache_stats.acc_balance = meta.cache_stats.last_balance;
    }
    Ok(meta)
}

pub fn parse_credit_refresh_response(v: Value) -> Result<CreditRefreshResponse, String> {
    if v.is_array() {
        let items: Vec<CreditRowItem> =
            serde_json::from_value(v).map_err(|e| format!("解析資券清單失敗: {e}"))?;
        let count = items.len();
        return Ok(CreditRefreshResponse {
            offline: false,
            credit_count: count,
            short_source_count: count,
            items,
        });
    }
    serde_json::from_value(v).map_err(|e| format!("解析資券更新回應失敗: {e}"))
}

/// Format an epoch-nanosecond string into a human-readable `YYYY-MM-DD HH:MM:SS` timestamp.
pub fn format_ns_or_raw(ts: &str) -> String {
    if let Ok(ns) = ts.trim().parse::<i64>() {
        let secs = if ns.abs() > 1_000_000_000_000_000 {
            ns / 1_000_000_000
        } else if ns.abs() > 1_000_000_000_000 {
            ns / 1_000
        } else {
            ns
        };
        if let Some(dt) = chrono::DateTime::from_timestamp(secs, 0) {
            return dt.format("%Y-%m-%d %H:%M:%S").to_string();
        }
    }
    ts.to_string()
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
    #[serde(deserialize_with = "de_null_default")]
    pub profit_loss_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub positions_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub contracts_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub daily_quotes_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub kbars_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub last_sync_at: String,
    #[serde(deserialize_with = "de_opt_f64_or_string")]
    pub last_balance: Option<f64>,
    #[serde(deserialize_with = "de_opt_f64_or_string")]
    pub acc_balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MetaResponse {
    pub cache_stats: CacheStats,
    #[serde(deserialize_with = "de_null_default")]
    pub usage_mb: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub usage_limit_mb: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub connections: i64,
    pub market_session: MarketSessionInfo,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub offline_mode: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AccountBalanceResponse {
    #[serde(deserialize_with = "de_opt_f64_or_string")]
    pub acc_balance: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub updated_at: String,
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
    #[serde(deserialize_with = "de_null_default")]
    pub trade_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub symbol_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_pnl: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_return_pct: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub gross_profit: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub gross_loss: f64,
    pub profit_factor: Option<f64>,
    pub avg_win: Option<f64>,
    pub avg_loss: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub total_fee: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_tax: f64,
    pub avg_holding_days: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub pos_count: i64,
    #[serde(alias = "pos_cost", deserialize_with = "de_null_default")]
    pub pos_total_cost: f64,
    #[serde(alias = "pos_mv", deserialize_with = "de_null_default")]
    pub pos_market_value: f64,
    #[serde(alias = "pos_pnl", deserialize_with = "de_null_default")]
    pub pos_unrealized_pnl: f64,
    #[serde(alias = "pos_ex_div", deserialize_with = "de_null_default")]
    pub pos_ex_dividends: f64,
    #[serde(deserialize_with = "de_opt_f64_or_string")]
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
    #[serde(deserialize_with = "de_null_default")]
    pub snapshot_date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub acc_balance: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_market_value: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_unrealized_pnl: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_ex_dividends: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SettlementItem {
    #[serde(deserialize_with = "de_null_default")]
    pub t_day: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub amount: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TradingLimitsResponse {
    #[serde(deserialize_with = "de_null_default")]
    pub trading_limit: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub trading_used: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub trading_available: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub margin_limit: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub margin_used: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub margin_available: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub short_limit: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub short_used: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub short_available: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub updated_at: String,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub stale: bool,
    #[serde(alias = "message", deserialize_with = "de_null_default")]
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
    #[serde(deserialize_with = "de_string_or_number")]
    pub id: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub direction: String,
    #[serde(deserialize_with = "de_null_default")]
    pub quantity: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub avg_price: f64,
    #[serde(alias = "price", deserialize_with = "de_null_default")]
    pub price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub last_price: f64,
    #[serde(alias = "total_cost", deserialize_with = "de_null_default")]
    pub cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub market_value: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub pnl: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub pnl_pct: f64,
    #[serde(alias = "return_with_div_pct", deserialize_with = "de_null_default")]
    pub return_pct: f64,
    #[serde(alias = "total_ex_dividends", deserialize_with = "de_null_default")]
    pub ex_dividends: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub yd_quantity: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub cond: String,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_punish: bool,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_notice: bool,
    #[serde(deserialize_with = "de_null_default")]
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
    #[serde(deserialize_with = "de_opt_f64_or_string")]
    pub acc_balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DcaVsLotItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub lot_type: String,
    #[serde(alias = "lot_type_label", deserialize_with = "de_null_default")]
    pub buy_type: String,
    #[serde(deserialize_with = "de_null_default")]
    pub buy_count: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_shares: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub avg_cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub unrealized_pnl: f64,
    #[serde(alias = "total_ex_dividends", deserialize_with = "de_null_default")]
    pub ex_dividends: f64,
    #[serde(alias = "total_return_with_div", deserialize_with = "de_null_default")]
    pub total_pnl_with_div: f64,
    #[serde(alias = "return_with_div_pct", deserialize_with = "de_null_default")]
    pub return_pct_with_div: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RealizedItem {
    #[serde(deserialize_with = "de_string_or_number")]
    pub id: String,
    #[serde(deserialize_with = "de_null_default")]
    pub date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub quantity: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub sell_price: f64,
    #[serde(alias = "price", deserialize_with = "de_null_default")]
    pub price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub buy_cost: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub sell_amount: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub pnl: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub return_pct: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_fee: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_tax: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub ex_dividend_amt: f64,
    pub holding_days: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub cond: String,
    #[serde(deserialize_with = "de_null_default")]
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
    #[serde(deserialize_with = "de_null_default")]
    pub rank_pos: i32,
    #[serde(alias = "trade_date", deserialize_with = "de_null_default")]
    pub date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub open: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub high: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub low: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub close: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub change_price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub price_range: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_amount: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub volume_ratio: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub rank_value: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DailyQuoteItem {
    #[serde(deserialize_with = "de_null_default")]
    pub trade_date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub open: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub high: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub low: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub close: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub transactions: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub amount: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub amplitude_pct: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub change_pct: f64,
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
    #[serde(deserialize_with = "de_null_default")]
    pub region: String,
    #[serde(deserialize_with = "de_null_default")]
    pub security_type: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub exchange: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub category: String,
    #[serde(deserialize_with = "de_null_default")]
    pub currency: String,
    pub reference: Option<f64>,
    pub limit_up: Option<f64>,
    pub limit_down: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub day_trade: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ContractInfoResponse {
    #[serde(deserialize_with = "de_null_default")]
    pub region: String,
    #[serde(deserialize_with = "de_null_default")]
    pub security_type: String,
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub exchange: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub category: String,
    #[serde(deserialize_with = "de_null_default")]
    pub currency: String,
    pub reference: Option<f64>,
    pub limit_up: Option<f64>,
    pub limit_down: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub day_trade: String,
    pub margin_loan_ratio: Option<f64>,
    pub short_margin_ratio: Option<f64>,
    pub margin_unit: Option<i64>,
    pub short_unit: Option<i64>,
    #[serde(deserialize_with = "de_opt_short_stock_source")]
    pub short_stock_source: Option<i64>,
    pub credit: Option<CreditEnquireItem>,
    pub punish: Vec<PunishItem>,
    pub notice: Vec<NoticeItem>,
    #[serde(deserialize_with = "de_null_default")]
    pub disposition_level: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub attention_flag: i32,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub etf_constituent: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub industry_l1: String,
    #[serde(deserialize_with = "de_null_default")]
    pub industry_l2: String,
    #[serde(deserialize_with = "de_null_default")]
    pub fund_category: String,
    #[serde(deserialize_with = "de_null_default")]
    pub fund_sponsor: String,
    pub expense_ratio: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub dividend_frequency: String,
    pub snapshot: Option<MarketSnapshot>,
}

impl ContractInfoResponse {
    pub fn display_margin_unit(&self) -> Option<i64> {
        self.credit
            .as_ref()
            .map(|c| c.margin_unit)
            .or(self.margin_unit)
    }

    pub fn display_short_unit(&self) -> Option<i64> {
        self.credit
            .as_ref()
            .map(|c| c.short_unit)
            .or(self.short_unit)
    }

    pub fn display_margin_loan_pct(&self) -> Option<f64> {
        self.credit
            .as_ref()
            .map(|c| c.margin_loan_ratio as f64)
            .or_else(|| {
                self.margin_loan_ratio
                    .map(|r| if r <= 2.0 { r * 100.0 } else { r })
            })
    }

    pub fn display_short_margin_pct(&self) -> Option<f64> {
        self.credit
            .as_ref()
            .map(|c| c.short_margin_ratio as f64)
            .or_else(|| {
                self.short_margin_ratio
                    .map(|r| if r <= 5.0 { r * 100.0 } else { r })
            })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct KbarPoint {
    #[serde(deserialize_with = "de_string_or_number")]
    pub ts: String,
    #[serde(deserialize_with = "de_null_default")]
    pub time: String,
    #[serde(deserialize_with = "de_null_default")]
    pub open: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub high: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub low: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub close: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub amount: f64,
    pub vwap: Option<f64>,
}

impl KbarPoint {
    pub fn display_ts(&self) -> String {
        if !self.time.is_empty() {
            self.time.clone()
        } else {
            format_ns_or_raw(&self.ts)
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TickItem {
    #[serde(deserialize_with = "de_string_or_number")]
    pub ts: String,
    #[serde(deserialize_with = "de_null_default")]
    pub time: String,
    #[serde(deserialize_with = "de_null_default")]
    pub close: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub bid_price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub bid_volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub ask_price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub ask_volume: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub tick_type: i32,
}

impl TickItem {
    pub fn display_time(&self) -> String {
        if !self.time.is_empty() {
            self.time.clone()
        } else {
            format_ns_or_raw(&self.ts)
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndustryGroupItem {
    #[serde(deserialize_with = "de_null_default")]
    pub category: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub item_count: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub equal_weight_pct_chg: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub weighted_pct_chg: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub points: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub reference_weight_ppm: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_amount: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub amount_share_bps: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub advance_count: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub decline_count: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub unchanged_count: i32,
    #[serde(deserialize_with = "de_null_default")]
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
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub category: String,
    #[serde(deserialize_with = "de_null_default")]
    pub price: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub reference: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub price_chg: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub pct_chg: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub points: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub reference_weight_ppm: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub total_amount: f64,
    #[serde(deserialize_with = "de_null_default")]
    pub amount_share_bps: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct IndexComponentsResponse {
    #[serde(deserialize_with = "de_null_default")]
    pub index_code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub calculated_at: String,
    pub industries: Vec<IndustryGroupItem>,
    pub top_contributors: Vec<IndexComponentEntry>,
    pub components: Vec<IndexComponentEntry>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RiskRadarItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub sources: String,
    #[serde(alias = "punish_status", deserialize_with = "de_null_default")]
    pub punish: String,
    #[serde(deserialize_with = "de_null_default")]
    pub punish_end_date: String,
    #[serde(alias = "notice_status", deserialize_with = "de_null_default")]
    pub notice: String,
    #[serde(deserialize_with = "de_null_default")]
    pub trading_suspended: i32,
    pub margin_unit: Option<i64>,
    pub short_unit: Option<i64>,
    pub short_stock_source: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PunishItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub start_date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub end_date: String,
    #[serde(deserialize_with = "de_null_default")]
    pub interval: String,
    pub unit_limit: Option<f64>,
    pub total_limit: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub description: String,
    #[serde(deserialize_with = "de_null_default")]
    pub announced_date: String,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_held: bool,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_watched: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NoticeItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub announced_date: String,
    pub close: Option<f64>,
    #[serde(deserialize_with = "de_null_default")]
    pub reason: String,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_held: bool,
    #[serde(deserialize_with = "de_bool_or_int")]
    pub is_watched: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreditEnquireItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub update_time: String,
    #[serde(deserialize_with = "de_null_default")]
    pub system: String,
    #[serde(deserialize_with = "de_null_default")]
    pub margin_unit: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub short_unit: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub margin_loan_ratio: i64,
    #[serde(deserialize_with = "de_null_default")]
    pub short_margin_ratio: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreditRowItem {
    #[serde(deserialize_with = "de_null_default")]
    pub code: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub update_time: String,
    #[serde(deserialize_with = "de_null_default")]
    pub system: String,
    pub margin_unit: Option<i64>,
    pub short_unit: Option<i64>,
    pub margin_loan_ratio: Option<i64>,
    pub short_margin_ratio: Option<i64>,
    pub short_stock_source: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreditRefreshResponse {
    #[serde(deserialize_with = "de_bool_or_int")]
    pub offline: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub credit_count: usize,
    #[serde(deserialize_with = "de_null_default")]
    pub short_source_count: usize,
    pub items: Vec<CreditRowItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamTarget {
    pub code: String,
    pub region: String,
    pub security_type: String,
}

impl StreamTarget {
    pub fn from_code(raw: &str) -> Self {
        let code = raw.trim().to_uppercase();
        let is_index = code.starts_with("IX") || code == "NDX";
        let is_us = !is_index
            && !code.is_empty()
            && code.chars().all(|c| c.is_ascii_alphabetic() || c == '.' || c == '-');
        Self {
            code,
            region: if is_us || raw.eq_ignore_ascii_case("NDX") {
                "US".to_string()
            } else {
                "TW".to_string()
            },
            security_type: if is_index {
                "IND".to_string()
            } else {
                "STK".to_string()
            },
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StreamSubscriptionRequest {
    pub ticks: Vec<StreamTarget>,
    pub bidasks: Vec<StreamTarget>,
    pub odd_lots: Vec<StreamTarget>,
    pub kbars: Vec<StreamTarget>,
    pub index_streams: bool,
    pub index_codes: Vec<String>,
    pub scanner_signals: Vec<String>,
    pub scanner_exchanges: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlPresetItem {
    #[serde(alias = "id", deserialize_with = "de_null_default")]
    pub key: String,
    #[serde(alias = "name", deserialize_with = "de_null_default")]
    pub title: String,
    #[serde(deserialize_with = "de_null_default")]
    pub description: String,
    #[serde(deserialize_with = "de_null_default")]
    pub sql: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlSchemaColumn {
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(alias = "type", deserialize_with = "de_null_default")]
    pub col_type: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlSchemaObject {
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    pub columns: Vec<SqlSchemaColumn>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlPresetsResponse {
    #[serde(deserialize_with = "de_null_default")]
    pub duckdb_version: String,
    pub presets: Vec<SqlPresetItem>,
    #[serde(deserialize_with = "de_schema_objects")]
    pub tables: Vec<SqlSchemaObject>,
    #[serde(deserialize_with = "de_schema_objects")]
    pub views: Vec<SqlSchemaObject>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqlQueryResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub row_count: usize,
    pub elapsed_ms: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_backend_meta_and_overview_kpis() {
        let meta_json = json!({
            "profit_loss_count": 35,
            "positions_count": 6,
            "contracts_count": 20,
            "daily_quotes_count": 2003,
            "kbars_count": 1277,
            "last_sync_at": "2026-12-21 20:48:19",
            "last_balance": "40720",
            "usage_mb": 12.5,
            "usage_limit_mb": 500.0,
            "connections": 1,
            "market_session": { "tw": "closed", "us": "pre_market" },
            "offline_mode": true
        });
        let meta = parse_meta_response(meta_json).unwrap();
        assert_eq!(meta.cache_stats.profit_loss_count, 35);
        assert_eq!(meta.cache_stats.positions_count, 6);
        assert_eq!(meta.cache_stats.daily_quotes_count, 2003);
        assert_eq!(meta.cache_stats.acc_balance, Some(40720.0));
        assert_eq!(meta.market_session.tw, "closed");

        let kpi_json = json!({
            "trade_count": 35,
            "symbol_count": 16,
            "total_pnl": 671563.0,
            "total_cost": 6229670.0,
            "total_return_pct": 10.78,
            "gross_profit": 793980.0,
            "gross_loss": 122417.0,
            "profit_factor": 6.4858,
            "avg_win": 33082.5,
            "avg_loss": -11128.8,
            "total_fee": 1234.0,
            "total_tax": 5678.0,
            "avg_holding_days": 42.3,
            "pos_count": 6,
            "pos_cost": 3887754.0,
            "pos_mv": 3329264.0,
            "pos_pnl": -558490.0,
            "pos_ex_div": 166018.0,
            "acc_balance": 40720.0
        });
        let kpis: OverviewKpis = serde_json::from_value(kpi_json).unwrap();
        assert_eq!(kpis.pos_count, 6);
        assert!((kpis.pos_total_cost - 3887754.0).abs() < 0.01);
        assert!((kpis.pos_market_value - 3329264.0).abs() < 0.01);
        assert!((kpis.pos_unrealized_pnl - (-558490.0)).abs() < 0.01);
        assert!((kpis.pos_ex_dividends - 166018.0).abs() < 0.01);
        assert_eq!(kpis.acc_balance, Some(40720.0));
    }

    #[test]
    fn parses_real_backend_realized_positions_and_dca() {
        let realized_json = json!({
            "total": 35,
            "page": 1,
            "page_size": 2,
            "items": [{
                "id": 35,
                "date": "2026-11-30",
                "code": "00984D",
                "name": "主動聯博全球非投",
                "quantity": 2000,
                "sell_price": 9.64,
                "sell_amount": 19280.0,
                "buy_cost": 19155.0,
                "pnl": 125.0,
                "return_pct": 0.65,
                "holding_days": 14.0,
                "cond": "Cash",
                "dseq": "A001"
            }]
        });
        let realized: RealizedListResponse = serde_json::from_value(realized_json).unwrap();
        assert_eq!(realized.total, 35);
        assert_eq!(realized.items[0].id, "35");
        assert!((realized.items[0].display_sell_price() - 9.64).abs() < 0.001);

        let pos_json = json!({
            "positions": [{
                "code": "00400A",
                "name": "主動國泰動能高息",
                "quantity": 93165,
                "avg_price": 13.08,
                "last_price": 11.04,
                "pnl": -192891.0,
                "total_cost": 1218949.0,
                "market_value": 1026058.0,
                "total_ex_dividends": 47139.0,
                "pnl_pct": -15.82,
                "return_with_div_pct": -11.96,
                "is_punish": false,
                "is_notice": false,
                "lots": []
            }],
            "settlements": [{"t_day": 0, "date": "2026-12-21", "amount": 0.0}]
        });
        let pos: PositionsResponse = serde_json::from_value(pos_json).unwrap();
        assert_eq!(pos.positions.len(), 1);
        assert!((pos.positions[0].cost - 1218949.0).abs() < 0.01);
        assert!((pos.positions[0].ex_dividends - 47139.0).abs() < 0.01);
        assert!((pos.positions[0].return_pct - (-11.96)).abs() < 0.01);

        let dca_json = json!([{
            "code": "00400A",
            "name": "主動國泰動能高息",
            "lot_type": "odd_lot",
            "lot_type_label": "零股/定期定額",
            "buy_count": 12,
            "total_shares": 7165,
            "total_cost": 93251.0,
            "avg_cost": 13.01,
            "unrealized_pnl": -14337.0,
            "total_ex_dividends": 3500.0,
            "total_return_with_div": -10837.0,
            "return_with_div_pct": -11.62
        }]);
        let dca: Vec<DcaVsLotItem> = serde_json::from_value(dca_json).unwrap();
        assert_eq!(dca[0].buy_type, "零股/定期定額");
        assert!((dca[0].ex_dividends - 3500.0).abs() < 0.01);
        assert!((dca[0].total_pnl_with_div - (-10837.0)).abs() < 0.01);
        assert!((dca[0].return_pct_with_div - (-11.62)).abs() < 0.01);
    }

    #[test]
    fn parses_real_backend_market_contract_risk_and_sql_presets() {
        let scanners_json = json!({
            "scanner_type": "AmountRank",
            "trade_date": "2026-12-21",
            "items": [{
                "rank_pos": 1,
                "trade_date": "2026-12-21",
                "code": "2330",
                "name": "台積電          ",
                "open": 2160.0,
                "high": 2200.0,
                "low": 2145.0,
                "close": 2195.0,
                "change_price": 70.0,
                "price_range": 55.0,
                "total_volume": 25771,
                "total_amount": 56167960000.0,
                "volume_ratio": null,
                "rank_value": 56167960000.0
            }]
        });
        let scanners: Vec<ScannerItem> = parse_list(scanners_json, &["items"]).unwrap();
        assert_eq!(scanners.len(), 1);
        assert_eq!(scanners[0].date, "2026-12-21");

        let kbar_json = json!([{
            "ts": 1797238800000000000_i64,
            "time": "2026-12-14 09:00:00",
            "open": 2045.0,
            "high": 2080.0,
            "low": 2045.0,
            "close": 2065.0,
            "volume": 4788,
            "amount": 9858035000.0,
            "vwap": 2058.9046
        }]);
        let bars: Vec<KbarPoint> = parse_list(kbar_json, &["items"]).unwrap();
        assert_eq!(bars[0].display_ts(), "2026-12-14 09:00:00");

        let ticks_json = json!({
            "region": "TW",
            "code": "2330",
            "date": "2026-12-22",
            "offline": false,
            "items": [{
                "ts": 1797863400000000000_i64,
                "close": 2195.0,
                "volume": 10,
                "bid_price": null,
                "bid_volume": null,
                "ask_price": 2195.0,
                "ask_volume": 5,
                "tick_type": 1
            }]
        });
        let ticks: Vec<TickItem> = parse_list(ticks_json, &["items"]).unwrap();
        assert_eq!(ticks.len(), 1);
        assert!(ticks[0].display_time().contains("2026-12-21"));

        let contract_json = json!({
            "region": "TW",
            "security_type": "STK",
            "code": "2330",
            "name": "台積電",
            "margin_loan_ratio": 0.6,
            "short_margin_ratio": 1.5,
            "etf_constituent": 1,
            "credit": {
                "code": "2330",
                "margin_unit": 768,
                "short_unit": 0,
                "margin_loan_ratio": 60,
                "short_margin_ratio": 150
            },
            "short_stock_source": {
                "code": "2330",
                "short_stock_source": 42,
                "ts": 1797857298000000000_i64
            },
            "punish": [],
            "notice": []
        });
        let ci: ContractInfoResponse = serde_json::from_value(contract_json).unwrap();
        assert!(ci.etf_constituent);
        assert_eq!(ci.display_margin_unit(), Some(768));
        assert_eq!(ci.display_margin_loan_pct(), Some(60.0));
        assert_eq!(ci.short_stock_source, Some(42));

        let radar_json = json!([{
            "code": "6614",
            "name": "資拓宏宇",
            "sources": "自選",
            "punish_status": "處置(2分鐘)",
            "punish_end_date": "2026-12-30",
            "notice_status": "注意(2026-12-21)",
            "trading_suspended": 0
        }]);
        let radar: Vec<RiskRadarItem> = parse_list(radar_json, &["items"]).unwrap();
        assert_eq!(radar[0].punish, "處置(2分鐘)");
        assert_eq!(radar[0].notice, "注意(2026-12-21)");

        let credit_json = json!({
            "offline": true,
            "credit_count": 0,
            "short_source_count": 0,
            "items": [{
                "code": "0050",
                "name": "元大台灣50",
                "update_time": "2026-12-21 12:48:18",
                "margin_unit": 52087,
                "short_unit": 0,
                "margin_loan_ratio": 60,
                "short_margin_ratio": 150,
                "short_stock_source": 0
            }]
        });
        let credit = parse_credit_refresh_response(credit_json).unwrap();
        assert!(credit.offline);
        assert_eq!(credit.items.len(), 1);
        assert_eq!(credit.items[0].margin_unit, Some(52087));

        let presets_json = json!({
            "duckdb_version": "2.0.1",
            "presets": [{ "id": "monthly_pnl", "title": "月度損益", "sql": "SELECT 1;" }],
            "tables": [{ "name": "meta", "columns": [{ "name": "key", "type": "VARCHAR" }] }],
            "views": [{ "name": "v_realized_trades", "columns": [{ "name": "code", "type": "VARCHAR" }] }]
        });
        let presets: SqlPresetsResponse = serde_json::from_value(presets_json).unwrap();
        assert_eq!(presets.presets[0].key, "monthly_pnl");
        assert_eq!(presets.tables[0].name, "meta");
        assert_eq!(presets.views[0].name, "v_realized_trades");
        assert_eq!(presets.views[0].columns[0].col_type, "VARCHAR");

        let sub_req = StreamSubscriptionRequest {
            ticks: vec![StreamTarget::from_code("2330"), StreamTarget::from_code("AAPL")],
            ..Default::default()
        };
        let sub_val = serde_json::to_value(&sub_req).unwrap();
        assert_eq!(sub_val["ticks"][0]["region"], "TW");
        assert_eq!(sub_val["ticks"][1]["region"], "US");
    }
}
