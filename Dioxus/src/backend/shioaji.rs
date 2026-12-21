//! Strictly READ-ONLY Shioaji 1.8.1 HTTP server manager and client.
//!
//! Security & Safety Guarantees:
//! - Spawns `tools/shioaji.exe server start --production --no-open` lazily on an ephemeral
//!   localhost port (`SJ_HTTP_ADDR=127.0.0.1:<port>`) with `CREATE_NO_WINDOW` and a Windows
//!   Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `Drop` cleanup so zero orphan
//!   processes ever remain.
//! - Passes `SJ_API_KEY` and `SJ_SEC_KEY` solely into the spawned child process environment;
//!   never logs, prints, or returns credentials in HTTP responses.
//! - Calls ONLY strictly read-only portfolio/data/quote-stream endpoints of `shioaji.exe server`.
//! - Gracefully falls back to offline mode if credentials or `shioaji.exe` are unavailable.

use crate::backend::{
    load_shioaji_credentials, resolve_repo_root, sanitize_error_message, ShioajiCredentials,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::env;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const DEFAULT_SHIOAJI_VERSION: &str = "1.8.1";

#[derive(Debug, Clone)]
pub struct ShioajiError {
    pub code: String,
    pub message: String,
    pub status_code: u16,
}

impl ShioajiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, status_code: u16) -> Self {
        Self {
            code: code.into(),
            message: sanitize_error_message(&message.into()),
            status_code,
        }
    }

    pub fn missing_credentials() -> Self {
        Self::new(
            "MISSING_CREDENTIALS",
            "目前為離線模式（未偵測到 SJ_API_KEY / SJ_SEC_KEY，請於根目錄 .env 設定唯讀金鑰）。",
            503,
        )
    }

    pub fn missing_binary() -> Self {
        Self::new(
            "SHIOAJI_BIN_MISSING",
            "找不到 tools/shioaji.exe（可設定 DAHOW_SHIOAJI_BIN 或將 shioaji.exe 置於 tools/）。",
            503,
        )
    }

    pub fn unsigned_account() -> Self {
        Self::new(
            "UNSIGNED_ACCOUNT",
            "證券帳號尚未通過正式環境審核（signed=False），無法查詢正式帳務。",
            403,
        )
    }

    pub fn rate_limit(kind: &str, limit: u32) -> Self {
        Self::new(
            "INTRADAY_LIMIT_REACHED",
            format!("為避免觸發永豐金盤中限流，今日 {kind} 查詢已達安全上限（{limit} 次）。"),
            429,
        )
    }

    pub fn quota_guard(used_mb: f64, limit_mb: f64) -> Self {
        Self::new(
            "QUOTA_GUARD_TRIGGERED",
            format!(
                "今日 API 流量已達 {used_mb:.1} MB / {limit_mb:.0} MB（≥80% 保護閾值），已暫停大型行情查詢。"
            ),
            429,
        )
    }
}

impl std::fmt::Display for ShioajiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ShioajiError {}

#[cfg(windows)]
struct WinJobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
// SAFETY: Win32 Job Object HANDLE is an opaque kernel handle safe to transfer across threads.
unsafe impl Send for WinJobHandle {}

#[cfg(windows)]
impl Drop for WinJobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Handle was created by CreateJobObjectW and owned exclusively by WinJobHandle.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct ManagedServer {
    base_url: String,
    version: String,
    child: Child,
    #[cfg(windows)]
    _job_handle: Option<WinJobHandle>,
}

impl ManagedServer {
    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(windows)]
        {
            self._job_handle = None;
        }
    }
}

impl Drop for ManagedServer {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Manages a single lazily-started read-only `shioaji.exe server` subprocess and HTTP client.
pub struct ReadOnlyShioajiClient {
    http: Client,
    server: Mutex<Option<ManagedServer>>,
    throttle_lock: tokio::sync::Mutex<Instant>,
}

impl ReadOnlyShioajiClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            server: Mutex::new(None),
            throttle_lock: tokio::sync::Mutex::new(Instant::now() - Duration::from_secs(5)),
        }
    }

    pub fn http_client(&self) -> &Client {
        &self.http
    }

    pub fn is_online_capable(&self) -> bool {
        load_shioaji_credentials().is_some() && resolve_shioaji_binary().is_some()
    }

    pub fn detected_version(&self) -> String {
        let guard = self.server.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref srv) = *guard {
            if !srv.version.is_empty() {
                return srv.version.clone();
            }
        }
        DEFAULT_SHIOAJI_VERSION.to_string()
    }

    pub fn shutdown(&self) {
        let mut guard = self.server.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut srv) = guard.take() {
            srv.terminate();
        }
    }

    /// Enforce conservative pacing (>= 250 ms between accounting/query requests -> <= 20 req / 5s).
    pub async fn throttle(&self) {
        let mut last = self.throttle_lock.lock().await;
        let min_gap = Duration::from_millis(250);
        let elapsed = last.elapsed();
        if elapsed < min_gap {
            tokio::time::sleep(min_gap - elapsed).await;
        }
        *last = Instant::now();
    }

    /// Ensure the managed `shioaji.exe server` is running and healthy, returning its localhost URL.
    pub async fn ensure_server_url(&self) -> Result<String, ShioajiError> {
        {
            let mut guard = self.server.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut srv) = *guard {
                match srv.child.try_wait() {
                    Ok(None) => return Ok(srv.base_url.clone()),
                    _ => {
                        let mut dead = guard.take();
                        if let Some(ref mut d) = dead {
                            d.terminate();
                        }
                    }
                }
            }
        }

        let creds = load_shioaji_credentials().ok_or_else(ShioajiError::missing_credentials)?;
        let bin = resolve_shioaji_binary().ok_or_else(ShioajiError::missing_binary)?;
        let port = pick_ephemeral_port().map_err(|e| ShioajiError::new("PORT_BIND_ERROR", e, 500))?;
        let base_url = format!("http://127.0.0.1:{port}");

        let (child, job_handle) = spawn_shioaji_server(&bin, port, &creds)?;

        // Wait up to 25 seconds for `/api/v1/health` to report ready.
        let health_url = format!("{base_url}/api/v1/health");
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut detected_ver = DEFAULT_SHIOAJI_VERSION.to_string();
        let mut ready = false;
        let mut child_box = Some(child);

        while Instant::now() < deadline {
            if let Some(ref mut c) = child_box {
                if let Ok(Some(status)) = c.try_wait() {
                    return Err(ShioajiError::new(
                        "SHIOAJI_SERVER_EXITED",
                        format!("shioaji.exe server 啟動期間提前結束（exit={status}）"),
                        502,
                    ));
                }
            }
            if let Ok(resp) = self
                .http
                .get(&health_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<Value>().await {
                        if let Some(ver) = v.get("version").and_then(Value::as_str) {
                            detected_ver = ver.to_string();
                        }
                        ready = true;
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        if !ready {
            if let Some(mut c) = child_box.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Err(ShioajiError::new(
                "SHIOAJI_START_TIMEOUT",
                "等待 shioaji.exe server 就緒逾時（25 秒）",
                504,
            ));
        }

        let srv = ManagedServer {
            base_url: base_url.clone(),
            version: detected_ver,
            child: child_box.expect("child present"),
            #[cfg(windows)]
            _job_handle: job_handle,
        };
        let mut guard = self.server.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(srv);
        Ok(base_url)
    }

    async fn get_json(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ShioajiError> {
        let base = self.ensure_server_url().await?;
        let resp = self
            .http
            .get(format!("{base}{path}"))
            .query(query)
            .send()
            .await
            .map_err(|e| ShioajiError::new("SHIOAJI_HTTP_ERROR", e.to_string(), 502))?;
        parse_shioaji_resp(resp).await
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ShioajiError> {
        let base = self.ensure_server_url().await?;
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .json(body)
            .send()
            .await
            .map_err(|e| ShioajiError::new("SHIOAJI_HTTP_ERROR", e.to_string(), 502))?;
        parse_shioaji_resp(resp).await
    }

    // =========================================================================
    // Strictly Read-Only Auth & Portfolio Endpoints
    // =========================================================================

    pub async fn accounts(&self) -> Result<Vec<Value>, ShioajiError> {
        let v = self.get_json("/api/v1/auth/accounts", &[]).await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// Pick the primary Taiwan stock account (`account_type == "S"`).
    pub async fn stock_account(&self) -> Result<Option<Value>, ShioajiError> {
        let accs = self.accounts().await?;
        Ok(accs
            .into_iter()
            .find(|a| a.get("account_type").and_then(Value::as_str) == Some("S")))
    }

    pub async fn usage(&self) -> Result<Value, ShioajiError> {
        self.get_json("/api/v1/auth/usage", &[]).await
    }

    pub async fn account_balance(&self, acc: Option<&Value>) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.post_json("/api/v1/portfolio/account_balance", &account_req_body(acc))
            .await
    }

    pub async fn positions(&self, acc: &Value) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let mut body = account_req_body(Some(acc));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("unit".to_string(), json!("Share"));
        }
        let v = self.post_json("/api/v1/portfolio/position_unit", &body).await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn position_detail(
        &self,
        acc: &Value,
        detail_id: i64,
    ) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let mut body = account_req_body(Some(acc));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("detail_id".to_string(), json!(detail_id));
            obj.insert("unit".to_string(), json!("Share"));
        }
        let v = self
            .post_json("/api/v1/portfolio/position_detail", &body)
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss(
        &self,
        acc: &Value,
        begin_date: &str,
        end_date: &str,
    ) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let mut body = account_req_body(Some(acc));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("begin_date".to_string(), json!(begin_date));
            obj.insert("end_date".to_string(), json!(end_date));
            obj.insert("unit".to_string(), json!("Share"));
        }
        let v = self.post_json("/api/v1/portfolio/profit_loss", &body).await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss_detail(
        &self,
        acc: &Value,
        detail_id: Value,
    ) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let mut body = account_req_body(Some(acc));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("detail_id".to_string(), detail_id);
            obj.insert("unit".to_string(), json!("Share"));
        }
        let v = self
            .post_json("/api/v1/portfolio/profit_loss_detail", &body)
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss_summary(
        &self,
        acc: &Value,
        begin_date: &str,
        end_date: &str,
    ) -> Result<Value, ShioajiError> {
        self.throttle().await;
        let mut body = account_req_body(Some(acc));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("begin_date".to_string(), json!(begin_date));
            obj.insert("end_date".to_string(), json!(end_date));
        }
        self.post_json("/api/v1/portfolio/profitloss_sum", &body)
            .await
    }

    pub async fn settlements(&self, acc: &Value) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let v = self
            .post_json("/api/v1/portfolio/settlements", &account_req_body(Some(acc)))
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn trading_limits(&self, acc: &Value) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.post_json(
            "/api/v1/portfolio/trading_limits",
            &account_req_body(Some(acc)),
        )
        .await
    }

    // =========================================================================
    // Strictly Read-Only Market Data & Regulatory Endpoints
    // =========================================================================

    pub async fn get_contract(
        &self,
        code: &str,
        region: &str,
        security_type: &str,
    ) -> Result<Option<Value>, ShioajiError> {
        let mut q = vec![("region", region.to_uppercase())];
        if !security_type.is_empty() {
            q.push(("security_type", security_type.to_uppercase()));
        }
        let path = format!("/api/v1/data/contracts/{}", code.trim().to_uppercase());
        match self.get_json(&path, &q).await {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.status_code == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn get_contract_info(
        &self,
        code: &str,
        region: &str,
        security_type: &str,
    ) -> Result<Option<Value>, ShioajiError> {
        let mut q = vec![("region", region.to_uppercase())];
        if !security_type.is_empty() {
            q.push(("security_type", security_type.to_uppercase()));
        }
        let path = format!("/api/v1/data/contracts/{}/info", code.trim().to_uppercase());
        match self.get_json(&path, &q).await {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.status_code == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn snapshots(&self, contracts: &[Value]) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let v = self
            .post_json("/api/v1/data/snapshots", &json!({ "contracts": contracts }))
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn daily_quotes(&self, date: &str) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.post_json(
            "/api/v1/data/daily_quotes",
            &json!({ "date": date, "exclude": true }),
        )
        .await
    }

    pub async fn kbars(
        &self,
        contract: &Value,
        start: &str,
        end: &str,
    ) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.post_json(
            "/api/v1/data/kbars",
            &json!({
                "contract": contract,
                "start": start,
                "end": end,
            }),
        )
        .await
    }

    pub async fn ticks(
        &self,
        contract: &Value,
        date: &str,
        last_cnt: Option<i32>,
        time_start: &str,
        time_end: &str,
    ) -> Result<Value, ShioajiError> {
        self.throttle().await;
        let mut body = json!({
            "contract": contract,
            "date": date,
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(cnt) = last_cnt.filter(|&c| c > 0) {
                obj.insert("query_type".to_string(), json!("LastCount"));
                obj.insert("last_cnt".to_string(), json!(cnt));
            } else if !time_start.is_empty() && !time_end.is_empty() {
                obj.insert("query_type".to_string(), json!("RangeTime"));
                obj.insert("time_start".to_string(), json!(time_start));
                obj.insert("time_end".to_string(), json!(time_end));
            } else {
                obj.insert("query_type".to_string(), json!("AllDay"));
            }
        }
        self.post_json("/api/v1/data/ticks", &body).await
    }

    pub async fn scanner(
        &self,
        scanner_type: &str,
        date: &str,
        descending: bool,
        count: u32,
    ) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        // Shioaji API quirk: `ascending=true` returns descending (largest-first) ranking!
        let v = self
            .post_json(
                "/api/v1/data/scanner",
                &json!({
                    "scanner_type": scanner_type,
                    "date": date,
                    "ascending": descending,
                    "count": count.clamp(1, 200),
                }),
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn credit_enquire(&self, contracts: &[Value]) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let v = self
            .post_json(
                "/api/v1/data/credit_enquire",
                &json!({ "contracts": contracts }),
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn short_stock_sources(
        &self,
        contracts: &[Value],
    ) -> Result<Vec<Value>, ShioajiError> {
        self.throttle().await;
        let v = self
            .post_json(
                "/api/v1/data/short_stock_sources",
                &json!({ "contracts": contracts }),
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    pub async fn regulatory_punish(&self) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.get_json("/api/v1/data/regulatory_punish", &[]).await
    }

    pub async fn regulatory_notice(&self) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.get_json("/api/v1/data/regulatory_notice", &[]).await
    }

    pub async fn index_components(&self, contract: &Value) -> Result<Value, ShioajiError> {
        self.throttle().await;
        self.post_json(
            "/api/v1/data/index_components",
            &json!({ "contract": contract }),
        )
        .await
    }

    // =========================================================================
    // Strictly Read-Only Market Quote Stream Endpoints (0-quota push)
    // =========================================================================

    pub async fn stream_subscribe_quote(
        &self,
        contract: &Value,
        quote_type: &str,
        intraday_odd: bool,
    ) -> Result<Value, ShioajiError> {
        let body = json!({
            "security_type": contract.get("security_type").and_then(Value::as_str).unwrap_or("STK"),
            "exchange": contract.get("exchange").and_then(Value::as_str).unwrap_or("TSE"),
            "code": contract.get("code").and_then(Value::as_str).unwrap_or(""),
            "quote_type": quote_type,
            "intraday_odd": intraday_odd,
        });
        self.post_json("/api/v1/stream/subscribe", &body).await
    }

    pub async fn stream_unsubscribe_quote(
        &self,
        contract: &Value,
        quote_type: &str,
        intraday_odd: bool,
    ) -> Result<Value, ShioajiError> {
        let body = json!({
            "security_type": contract.get("security_type").and_then(Value::as_str).unwrap_or("STK"),
            "exchange": contract.get("exchange").and_then(Value::as_str).unwrap_or("TSE"),
            "code": contract.get("code").and_then(Value::as_str).unwrap_or(""),
            "quote_type": quote_type,
            "intraday_odd": intraday_odd,
        });
        self.post_json("/api/v1/stream/unsubscribe", &body).await
    }

    pub async fn stream_subscribe_kbars(&self, stocks: &[Value]) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/kbars",
            &json!({ "stocks": stocks }),
        )
        .await
    }

    pub async fn stream_subscribe_scanner(
        &self,
        scanner: &Value,
        exchange: &str,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/scanner",
            &json!({
                "scanner": scanner,
                "region": "TW",
                "security_type": "STK",
                "exchange": exchange,
            }),
        )
        .await
    }

    pub async fn stream_subscribe_calculated_index(
        &self,
        index: &Value,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/calculated_index",
            &json!({ "index": index }),
        )
        .await
    }

    pub async fn stream_subscribe_index_contribution(
        &self,
        index: &Value,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/index_contribution",
            &json!({ "index": index, "ranking": "top10" }),
        )
        .await
    }
}

fn account_req_body(acc: Option<&Value>) -> Value {
    match acc {
        Some(a) => json!({
            "account_id": a.get("account_id").and_then(Value::as_str),
            "account_type": a.get("account_type").and_then(Value::as_str),
            "broker_id": a.get("broker_id").and_then(Value::as_str),
            "person_id": a.get("person_id").and_then(Value::as_str),
        }),
        None => json!({}),
    }
}

async fn parse_shioaji_resp(resp: reqwest::Response) -> Result<Value, ShioajiError> {
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| ShioajiError::new("SHIOAJI_READ_ERROR", e.to_string(), 502))?;
    if !status.is_success() {
        return Err(ShioajiError::new(
            "SHIOAJI_ERROR",
            format!("Shioaji HTTP {status}: {body}"),
            status.as_u16(),
        ));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&body)
        .map_err(|e| ShioajiError::new("SHIOAJI_JSON_ERROR", e.to_string(), 502))
}

/// Discover `tools/shioaji.exe` (honoring `DAHOW_SHIOAJI_BIN`, repo `tools/shioaji.exe`, or PATH).
pub fn resolve_shioaji_binary() -> Option<PathBuf> {
    if let Ok(p) = env::var("DAHOW_SHIOAJI_BIN") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let repo_tool = resolve_repo_root().join("tools").join(if cfg!(windows) {
        "shioaji.exe"
    } else {
        "shioaji"
    });
    if repo_tool.is_file() {
        return Some(repo_tool);
    }
    if let Ok(path_var) = env::var("PATH") {
        let exe_name = if cfg!(windows) {
            "shioaji.exe"
        } else {
            "shioaji"
        };
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn pick_ephemeral_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("無法配置暫時本機埠號: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("無法取得本機埠號: {e}"))?
        .port();
    drop(listener);
    Ok(port)
}

#[cfg(windows)]
fn spawn_shioaji_server(
    bin: &PathBuf,
    port: u16,
    creds: &ShioajiCredentials,
) -> Result<(Child, Option<WinJobHandle>), ShioajiError> {
    let mut cmd = Command::new(bin);
    cmd.args(["server", "start", "--production", "--no-open"])
        .env("SJ_HTTP_ADDR", format!("127.0.0.1:{port}"))
        .env("SJ_API_KEY", &creds.api_key)
        .env("SJ_SEC_KEY", &creds.secret_key)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let child = cmd.spawn().map_err(|e| {
        ShioajiError::new(
            "SHIOAJI_SPAWN_ERROR",
            format!("無法啟動 shioaji.exe server: {e}"),
            502,
        )
    })?;
    let job_handle = attach_windows_job(&child).map(WinJobHandle);
    Ok((child, job_handle))
}

#[cfg(not(windows))]
fn spawn_shioaji_server(
    bin: &PathBuf,
    port: u16,
    creds: &ShioajiCredentials,
) -> Result<(Child, ()), ShioajiError> {
    let mut cmd = Command::new(bin);
    cmd.args(["server", "start", "--production", "--no-open"])
        .env("SJ_HTTP_ADDR", format!("127.0.0.1:{port}"))
        .env("SJ_API_KEY", &creds.api_key)
        .env("SJ_SEC_KEY", &creds.secret_key)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let child = cmd.spawn().map_err(|e| {
        ShioajiError::new(
            "SHIOAJI_SPAWN_ERROR",
            format!("無法啟動 shioaji server: {e}"),
            502,
        )
    })?;
    Ok((child, ()))
}

#[cfg(windows)]
fn attach_windows_job(child: &Child) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use std::mem::size_of;
    use std::ptr;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    // SAFETY: Standard Win32 Job Object creation and child assignment so Windows
    // kills `shioaji.exe` automatically when the parent process exits or handle closes.
    unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok_info = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok_info == 0 {
            CloseHandle(job);
            return None;
        }
        let proc_handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, child.id());
        if proc_handle.is_null() {
            CloseHandle(job);
            return None;
        }
        let ok_assign = AssignProcessToJobObject(job, proc_handle);
        CloseHandle(proc_handle);
        if ok_assign == 0 {
            CloseHandle(job);
            return None;
        }
        Some(job)
    }
}
