//! Strictly read-only Shioaji 1.8.1 HTTP & SSE client managing a local `shioaji.exe` child process.
//!
//! Security & Lifecycle invariants:
//! - Read-only portfolio, market data, and streaming endpoints ONLY.
//! - Credentials (`SJ_API_KEY`, `SJ_SEC_KEY`) are passed solely to the spawned child process env
//!   and never logged or returned in responses.
//! - Spawns `shioaji.exe server start --production --no-open` hidden (`CREATE_NO_WINDOW`)
//!   and attaches it to a Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so it
//!   always exits cleanly when Tauri exits.
//! - Lazy startup with graceful offline fallback when credentials or binary are unavailable.

use std::collections::HashMap;
use std::fmt;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use chrono::{DateTime, NaiveDateTime, TimeZone};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{
    discover_shioaji_bin, load_shioaji_credentials, sanitize_error_message, taipei_offset,
};
use crate::job_object::{attach_kill_on_close, JobObject};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SHIOAJI_STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
pub const SHIOAJI_DEFAULT_VERSION: &str = "1.8.1";

#[derive(Debug)]
pub struct ShioajiError {
    pub code: &'static str,
    pub message: String,
    pub status_code: u16,
}

impl ShioajiError {
    pub fn new(code: &'static str, message: impl Into<String>, status_code: u16) -> Self {
        Self {
            code,
            message: sanitize_error_message(&message.into()),
            status_code,
        }
    }

    pub fn missing_credentials() -> Self {
        Self::new(
            "MISSING_CREDENTIALS",
            "目前為離線模式（未偵測到 SJ_API_KEY / SJ_SEC_KEY 或 shioaji.exe）。",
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

impl fmt::Display for ShioajiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ShioajiError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SjAccount {
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub account_type: String,
    #[serde(default)]
    pub broker_id: String,
    #[serde(default)]
    pub person_id: String,
    #[serde(default)]
    pub signed: bool,
    #[serde(default)]
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SjUsage {
    #[serde(default)]
    pub connections: i64,
    #[serde(default)]
    pub bytes: i64,
    #[serde(default)]
    pub limit_bytes: i64,
    #[serde(default)]
    pub remaining_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SjContractRef {
    pub code: String,
    pub exchange: String,
    #[serde(default = "default_tw")]
    pub region: String,
    pub security_type: String,
    #[serde(default)]
    pub target_code: Option<String>,
}

fn default_tw() -> String {
    "TW".to_string()
}

struct ManagedShioajiProcess {
    child: Child,
    job_object: Option<JobObject>,
    base_url: String,
    version: String,
}

impl ManagedShioajiProcess {
    fn terminate(mut self) {
        let pid = self.child.id();
        let had_job = self.job_object.is_some();
        drop(self.job_object.take());

        #[cfg(windows)]
        if !had_job {
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(windows))]
        let _ = (had_job, pid);

        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct InnerState {
    process: Option<ManagedShioajiProcess>,
    primary_account: Option<SjAccount>,
    contract_cache: HashMap<(String, String, String), SjContractRef>,
    version: String,
}

/// Strictly read-only client communicating with a managed local `shioaji.exe` HTTP server.
#[derive(Clone)]
pub struct ShioajiClient {
    http: Client,
    state: Arc<Mutex<InnerState>>,
    start_lock: Arc<tokio::sync::Mutex<()>>,
}

impl ShioajiClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .expect("build reqwest client");
        Self {
            http,
            state: Arc::new(Mutex::new(InnerState {
                process: None,
                primary_account: None,
                contract_cache: HashMap::new(),
                version: SHIOAJI_DEFAULT_VERSION.to_string(),
            })),
            start_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Returns whether local credentials AND `shioaji.exe` are available for online queries.
    pub fn can_go_online(&self) -> bool {
        load_shioaji_credentials().is_some() && discover_shioaji_bin().is_some()
    }

    pub fn is_offline_mode(&self) -> bool {
        !self.can_go_online()
    }

    pub fn version(&self) -> String {
        self.lock_state().version.clone()
    }

    pub fn http_client(&self) -> &Client {
        &self.http
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, InnerState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lazily spawns `shioaji.exe server start --production --no-open` on an ephemeral localhost port
    /// and waits until `GET /api/v1/health` responds 200 OK.
    #[allow(clippy::too_many_lines)]
    pub async fn ensure_started(&self) -> Result<String, ShioajiError> {
        // Fast path: already running and alive.
        {
            let mut guard = self.lock_state();
            if let Some(proc_ref) = guard.process.as_mut() {
                if let Ok(None) = proc_ref.child.try_wait() {
                    return Ok(proc_ref.base_url.clone());
                }
                if let Some(old) = guard.process.take() {
                    old.terminate();
                }
                guard.primary_account = None;
            }
        }

        let _startup_guard = self.start_lock.lock().await;
        // Double-check after acquiring startup lock.
        {
            let mut guard = self.lock_state();
            if let Some(proc_ref) = guard.process.as_mut() {
                if matches!(proc_ref.child.try_wait(), Ok(None)) {
                    return Ok(proc_ref.base_url.clone());
                }
            }
        }

        let creds = load_shioaji_credentials().ok_or_else(ShioajiError::missing_credentials)?;
        let bin: PathBuf = discover_shioaji_bin().ok_or_else(|| {
            ShioajiError::new(
                "SHIOAJI_BIN_MISSING",
                "找不到 tools/shioaji.exe（可設定 DAHOW_SHIOAJI_BIN）。",
                503,
            )
        })?;

        let port = pick_ephemeral_port().map_err(|e| {
            ShioajiError::new("PORT_BIND_ERROR", format!("無法配置本機連接埠：{e}"), 500)
        })?;
        let addr = format!("127.0.0.1:{port}");
        let base_url = format!("http://{addr}");

        let mut cmd = Command::new(&bin);
        cmd.args(["server", "start", "--production", "--no-open"])
            .env("SJ_HTTP_ADDR", &addr)
            .env("SJ_API_KEY", &creds.api_key)
            .env("SJ_SEC_KEY", &creds.secret_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd.spawn().map_err(|e| {
            ShioajiError::new(
                "SHIOAJI_SPAWN_ERROR",
                format!("啟動 shioaji.exe 失敗：{e}"),
                502,
            )
        })?;
        let job_object = attach_kill_on_close(&child);

        let mut managed = ManagedShioajiProcess {
            child,
            job_object,
            base_url: base_url.clone(),
            version: SHIOAJI_DEFAULT_VERSION.to_string(),
        };

        let deadline = Instant::now() + SHIOAJI_STARTUP_TIMEOUT;
        let health_url = format!("{base_url}/api/v1/health");
        let mut ready = false;

        while Instant::now() < deadline {
            if let Ok(Some(exit_status)) = managed.child.try_wait() {
                managed.terminate();
                return Err(ShioajiError::new(
                    "SHIOAJI_EARLY_EXIT",
                    format!("shioaji.exe 提前結束（{exit_status}），請檢查憑證設定。"),
                    502,
                ));
            }
            if let Ok(resp) = self
                .http
                .get(&health_url)
                .timeout(Duration::from_millis(1200))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<Value>().await {
                        if let Some(ver) = val.get("version").and_then(Value::as_str) {
                            managed.version = ver.to_string();
                        }
                    }
                    ready = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        if !ready {
            managed.terminate();
            return Err(ShioajiError::new(
                "SHIOAJI_STARTUP_TIMEOUT",
                "等待 shioaji.exe 啟動超時（25 秒）。",
                504,
            ));
        }

        let ver = managed.version.clone();
        {
            let mut guard = self.lock_state();
            guard.version = ver;
            guard.process = Some(managed);
        }

        Ok(base_url)
    }

    /// Terminates the managed `shioaji.exe` child process if running.
    pub fn shutdown(&self) {
        let mut guard = self.lock_state();
        if let Some(proc_owned) = guard.process.take() {
            proc_owned.terminate();
        }
        guard.primary_account = None;
    }

    async fn get_json(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ShioajiError> {
        let base = self.ensure_started().await?;
        let url = format!("{base}{path}");
        let resp = self
            .http
            .get(&url)
            .query(query)
            .send()
            .await
            .map_err(|e| ShioajiError::new("SHIOAJI_HTTP_ERROR", format!("Shioaji 連線失敗：{e}"), 502))?;
        parse_shioaji_response(resp).await
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ShioajiError> {
        let base = self.ensure_started().await?;
        let url = format!("{base}{path}");
        let resp = self
            .http
            .post(&url)
            .json(body)
            .send()
            .await
            .map_err(|e| ShioajiError::new("SHIOAJI_HTTP_ERROR", format!("Shioaji 連線失敗：{e}"), 502))?;
        parse_shioaji_response(resp).await
    }

    // ---------------- Auth & Account ----------------
    pub async fn accounts(&self) -> Result<Vec<SjAccount>, ShioajiError> {
        let val = self.get_json("/api/v1/auth/accounts", &[]).await?;
        serde_json::from_value(val).map_err(|e| {
            ShioajiError::new("SHIOAJI_DECODE_ERROR", format!("解析帳號清單失敗：{e}"), 502)
        })
    }

    pub async fn primary_stock_account(&self) -> Result<Option<SjAccount>, ShioajiError> {
        if let Some(cached) = self.lock_state().primary_account.clone() {
            return Ok(Some(cached));
        }
        let accs = self.accounts().await?;
        let picked = accs
            .iter()
            .find(|a| a.account_type.eq_ignore_ascii_case("S") && a.signed)
            .or_else(|| accs.iter().find(|a| a.account_type.eq_ignore_ascii_case("S")))
            .or_else(|| accs.first())
            .cloned();
        if let Some(ref acc) = picked {
            self.lock_state().primary_account = Some(acc.clone());
        }
        Ok(picked)
    }

    pub async fn usage(&self) -> Result<SjUsage, ShioajiError> {
        let val = self.get_json("/api/v1/auth/usage", &[]).await?;
        serde_json::from_value(val).map_err(|e| {
            ShioajiError::new("SHIOAJI_DECODE_ERROR", format!("解析流量配額失敗：{e}"), 502)
        })
    }

    // ---------------- Read-Only Portfolio ----------------
    pub async fn account_balance(&self, acc: &SjAccount) -> Result<Value, ShioajiError> {
        self.post_json("/api/v1/portfolio/account_balance", &account_body(acc))
            .await
    }

    pub async fn positions(&self, acc: &SjAccount) -> Result<Vec<Value>, ShioajiError> {
        let mut body = account_body(acc);
        body["unit"] = json!("Share");
        let val = self.post_json("/api/v1/portfolio/position_unit", &body).await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn position_detail(
        &self,
        acc: &SjAccount,
        detail_id: i64,
    ) -> Result<Vec<Value>, ShioajiError> {
        let mut body = account_body(acc);
        body["detail_id"] = json!(detail_id);
        body["unit"] = json!("Share");
        let val = self
            .post_json("/api/v1/portfolio/position_detail", &body)
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss(
        &self,
        acc: &SjAccount,
        begin_date: &str,
        end_date: &str,
    ) -> Result<Vec<Value>, ShioajiError> {
        let mut body = account_body(acc);
        body["begin_date"] = json!(begin_date);
        body["end_date"] = json!(end_date);
        body["unit"] = json!("Share");
        let val = self.post_json("/api/v1/portfolio/profit_loss", &body).await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss_detail(
        &self,
        acc: &SjAccount,
        detail_id: i64,
    ) -> Result<Vec<Value>, ShioajiError> {
        let mut body = account_body(acc);
        body["detail_id"] = json!(detail_id);
        body["unit"] = json!("Share");
        let val = self
            .post_json("/api/v1/portfolio/profit_loss_detail", &body)
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn profit_loss_summary(
        &self,
        acc: &SjAccount,
        begin_date: &str,
        end_date: &str,
    ) -> Result<Value, ShioajiError> {
        let mut body = account_body(acc);
        body["begin_date"] = json!(begin_date);
        body["end_date"] = json!(end_date);
        self.post_json("/api/v1/portfolio/profitloss_sum", &body).await
    }

    pub async fn settlements(&self, acc: &SjAccount) -> Result<Vec<Value>, ShioajiError> {
        let val = self
            .post_json("/api/v1/portfolio/settlements", &account_body(acc))
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn trading_limits(&self, acc: &SjAccount) -> Result<Value, ShioajiError> {
        self.post_json("/api/v1/portfolio/trading_limits", &account_body(acc))
            .await
    }

    // ---------------- Read-Only Market Data ----------------
    pub async fn resolve_contract(
        &self,
        region: &str,
        security_type: &str,
        code: &str,
    ) -> Result<Option<SjContractRef>, ShioajiError> {
        let reg = region.trim().to_uppercase();
        let sec = normalize_security_type(security_type);
        let norm_code = code.trim().to_uppercase();
        let key = (reg.clone(), sec.clone(), norm_code.clone());
        if let Some(cached) = self.lock_state().contract_cache.get(&key).cloned() {
            return Ok(Some(cached));
        }

        let path = format!("/api/v1/data/contracts/{norm_code}");
        let query = vec![
            ("region", reg.clone()),
            ("security_type", sec.clone()),
        ];
        match self.get_json(&path, &query).await {
            Ok(val) => {
                let contract: SjContractRef = serde_json::from_value(val).map_err(|e| {
                    ShioajiError::new("SHIOAJI_DECODE_ERROR", format!("解析合約失敗：{e}"), 502)
                })?;
                self.lock_state()
                    .contract_cache
                    .insert(key, contract.clone());
                Ok(Some(contract))
            }
            Err(err) if err.status_code == 404 => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub async fn contract_info(
        &self,
        region: &str,
        security_type: &str,
        code: &str,
    ) -> Result<Option<Value>, ShioajiError> {
        let reg = region.trim().to_uppercase();
        let sec = normalize_security_type(security_type);
        let norm_code = code.trim().to_uppercase();
        let path = format!("/api/v1/data/contracts/{norm_code}/info");
        let query = vec![("region", reg), ("security_type", sec)];
        match self.get_json(&path, &query).await {
            Ok(val) => Ok(Some(val)),
            Err(err) if err.status_code == 404 => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub async fn snapshots(&self, contracts: &[SjContractRef]) -> Result<Vec<Value>, ShioajiError> {
        let req_contracts: Vec<Value> = contracts.iter().map(contract_req_json).collect();
        let val = self
            .post_json("/api/v1/data/snapshots", &json!({ "contracts": req_contracts }))
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn daily_quotes(&self, date: &str) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/data/daily_quotes",
            &json!({ "date": date, "exclude": true }),
        )
        .await
    }

    pub async fn kbars(
        &self,
        contract: &SjContractRef,
        start: &str,
        end: &str,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/data/kbars",
            &json!({
                "contract": contract_req_json(contract),
                "start": start,
                "end": end,
            }),
        )
        .await
    }

    pub async fn ticks(
        &self,
        contract: &SjContractRef,
        date: &str,
        last_cnt: Option<i64>,
        time_start: &str,
        time_end: &str,
    ) -> Result<Value, ShioajiError> {
        let mut body = json!({
            "contract": contract_req_json(contract),
            "date": date,
        });
        if let Some(cnt) = last_cnt.filter(|&c| c > 0) {
            body["query_type"] = json!("LastCount");
            body["last_cnt"] = json!(cnt);
        } else if !time_start.is_empty() && !time_end.is_empty() {
            body["query_type"] = json!("RangeTime");
            body["time_start"] = json!(time_start);
            body["time_end"] = json!(time_end);
        } else {
            body["query_type"] = json!("AllDay");
        }
        self.post_json("/api/v1/data/ticks", &body).await
    }

    /// Queries Shioaji scanners.
    /// NOTE: In Shioaji's API, `ascending: true` returns results sorted DESCENDING (top values first).
    pub async fn scanner(
        &self,
        scanner_type: &str,
        date: &str,
        descending: bool,
        count: i64,
    ) -> Result<Vec<Value>, ShioajiError> {
        let val = self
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
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn credit_enquire(
        &self,
        contracts: &[SjContractRef],
    ) -> Result<Vec<Value>, ShioajiError> {
        let req_contracts: Vec<Value> = contracts.iter().map(contract_req_json).collect();
        let val = self
            .post_json(
                "/api/v1/data/credit_enquire",
                &json!({ "contracts": req_contracts }),
            )
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn short_stock_sources(
        &self,
        contracts: &[SjContractRef],
    ) -> Result<Vec<Value>, ShioajiError> {
        let req_contracts: Vec<Value> = contracts.iter().map(contract_req_json).collect();
        let val = self
            .post_json(
                "/api/v1/data/short_stock_sources",
                &json!({ "contracts": req_contracts }),
            )
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn regulatory_notice(&self) -> Result<Value, ShioajiError> {
        self.get_json("/api/v1/data/regulatory_notice", &[]).await
    }

    pub async fn regulatory_punish(&self) -> Result<Value, ShioajiError> {
        self.get_json("/api/v1/data/regulatory_punish", &[]).await
    }

    pub async fn index_components(&self, contract: &SjContractRef) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/data/index_components",
            &json!({ "contract": contract_req_json(contract) }),
        )
        .await
    }

    // ---------------- Zero-Quota Market Data Streaming ----------------
    pub async fn stream_subscribe_quote(
        &self,
        contract: &SjContractRef,
        quote_type: &str,
        intraday_odd: bool,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe",
            &json!({
                "security_type": contract.security_type,
                "exchange": contract.exchange,
                "code": contract.code,
                "quote_type": quote_type,
                "intraday_odd": intraday_odd,
            }),
        )
        .await
    }

    pub async fn stream_unsubscribe_quote(
        &self,
        contract: &SjContractRef,
        quote_type: &str,
        intraday_odd: bool,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/unsubscribe",
            &json!({
                "security_type": contract.security_type,
                "exchange": contract.exchange,
                "code": contract.code,
                "quote_type": quote_type,
                "intraday_odd": intraday_odd,
            }),
        )
        .await
    }

    pub async fn stream_subscribe_kbars(
        &self,
        contracts: &[SjContractRef],
    ) -> Result<Value, ShioajiError> {
        let stocks: Vec<Value> = contracts
            .iter()
            .map(|c| {
                json!({
                    "security_type": c.security_type,
                    "exchange": c.exchange,
                    "code": c.code,
                })
            })
            .collect();
        self.post_json("/api/v1/stream/subscribe/kbars", &json!({ "stocks": stocks }))
            .await
    }

    pub async fn stream_subscribe_calculated_index(
        &self,
        contract: &SjContractRef,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/calculated_index",
            &json!({
                "index": {
                    "security_type": contract.security_type,
                    "exchange": contract.exchange,
                    "code": contract.code,
                }
            }),
        )
        .await
    }

    pub async fn stream_subscribe_index_contribution(
        &self,
        contract: &SjContractRef,
    ) -> Result<Value, ShioajiError> {
        self.post_json(
            "/api/v1/stream/subscribe/index_contribution",
            &json!({
                "index": {
                    "security_type": contract.security_type,
                    "exchange": contract.exchange,
                    "code": contract.code,
                },
                "ranking": "Top10",
            }),
        )
        .await
    }

    pub async fn stream_subscribe_scanner(
        &self,
        scanner_name: &str,
        exchange: &str,
    ) -> Result<Value, ShioajiError> {
        let scanner_wire = map_scanner_selection(scanner_name);
        self.post_json(
            "/api/v1/stream/subscribe/scanner",
            &json!({
                "scanner": scanner_wire,
                "region": "TW",
                "security_type": "STK",
                "exchange": exchange.to_uppercase(),
            }),
        )
        .await
    }

    pub async fn stream_data_url(&self) -> Result<String, ShioajiError> {
        let base = self.ensure_started().await?;
        Ok(format!("{base}/api/v1/stream/data"))
    }
}

impl Default for ShioajiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ShioajiClient {
    fn drop(&mut self) {
        if Arc::strong_count(&self.state) == 1 {
            self.shutdown();
        }
    }
}

fn pick_ephemeral_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn account_body(acc: &SjAccount) -> Value {
    json!({
        "account_id": acc.account_id,
        "account_type": acc.account_type,
        "broker_id": acc.broker_id,
        "person_id": acc.person_id,
    })
}

fn contract_req_json(c: &SjContractRef) -> Value {
    json!({
        "code": c.code,
        "exchange": c.exchange,
        "region": c.region,
        "security_type": c.security_type,
        "target_code": c.target_code,
    })
}

pub fn normalize_security_type(raw: &str) -> String {
    match raw.trim().to_uppercase().as_str() {
        "IND" | "INDEX" => "IND".to_string(),
        "FUT" | "FUTURE" => "FUT".to_string(),
        "OPT" | "OPTION" => "OPT".to_string(),
        "WRT" | "WARRANT" => "WRT".to_string(),
        _ => "STK".to_string(),
    }
}

fn map_scanner_selection(name: &str) -> Value {
    match name.trim().to_lowercase().as_str() {
        "simtrade" => json!("simtrade"),
        "suspend" => json!("suspend"),
        "trade_surge" | "trade_price_surge" => {
            json!({"kind": "preset_rule", "id": "trade_price_surge"})
        }
        "trade_drop" | "trade_price_drop" => {
            json!({"kind": "preset_rule", "id": "trade_price_drop"})
        }
        "bid_surge" | "bid_price_surge" => json!({"kind": "preset_rule", "id": "bid_price_surge"}),
        "ask_drop" | "ask_price_drop" => json!({"kind": "preset_rule", "id": "ask_price_drop"}),
        other => json!({"kind": "preset_rule", "id": other}),
    }
}

async fn parse_shioaji_response(resp: reqwest::Response) -> Result<Value, ShioajiError> {
    let status = resp.status();
    let text = resp.text().await.map_err(|e| {
        ShioajiError::new("SHIOAJI_READ_ERROR", format!("讀取 Shioaji 回應失敗：{e}"), 502)
    })?;
    if !status.is_success() {
        let code_u16 = status.as_u16();
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(Value::as_str)))
                    .or_else(|| v.get("message").and_then(Value::as_str))
                    .or_else(|| v.get("detail").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("Shioaji HTTP {code_u16}: {text}"));
        return Err(ShioajiError::new("SHIOAJI_ERROR", msg, code_u16));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| {
        ShioajiError::new("SHIOAJI_DECODE_ERROR", format!("解析 Shioaji JSON 失敗：{e}"), 502)
    })
}

/// Parses an ISO/RFC3339 or Shioaji naive datetime string (Taipei local time) into epoch nanoseconds.
pub fn parse_datetime_to_epoch_ns(raw: &str) -> i64 {
    let s = raw.trim();
    if s.is_empty() {
        return 0;
    }
    if let Ok(n) = s.parse::<i64>() {
        return n;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return dt.timestamp_nanos_opt().unwrap_or(0);
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(dt) = taipei_offset().from_local_datetime(&ndt).single() {
                return dt.timestamp_nanos_opt().unwrap_or(0);
            }
        }
    }
    0
}

/// Normalizes a date string (`YYYYMMDD` or `YYYY-MM-DD...`) to `YYYY-MM-DD`.
pub fn normalize_date_str(raw: &str) -> String {
    let s = raw.trim();
    if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
        return format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]);
    }
    s.chars().take(10).collect()
}

/// Extracts `Option<f64>` from a JSON number or decimal string (e.g. Shioaji `IndexComponents`).
#[allow(clippy::cast_precision_loss)]
pub fn val_opt_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

/// Extracts `Option<i64>` from a JSON integer, float, or numeric string.
pub fn val_opt_i64(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

/// Extracts a trimmed string from a JSON scalar value.
pub fn val_str(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}
