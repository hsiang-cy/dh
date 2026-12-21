//! Self-contained pure-Rust backend for Dahow Dioxus Native.
//!
//! Architecture:
//! - Strictly READ-ONLY Shioaji HTTP server integration (`shioaji.rs`) — ZERO trading / CA / order calls.
//! - Independent local SQLite WAL storage at `Dioxus/data/dahow.db` (`storage.rs`).
//! - Pure-Rust DuckDB 2.0.1 analytical engine attaching SQLite in `READ_ONLY` mode (`analytics.rs`).
//! - Async background incremental sync engine with SSE progress/cancel (`sync_engine.rs`).
//! - Zero-quota SSE streaming hub capped at 200 subscriptions (`stream_hub.rs`).
//! - In-process `axum` localhost HTTP+SSE server on `127.0.0.1:0` with `X-Dahow-Token` auth (`server.rs`).
//! - Strictly ZERO win-rate metrics anywhere.

pub mod analytics;
pub mod server;
pub mod shioaji;
pub mod storage;
pub mod stream_hub;
pub mod sync_engine;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, Timelike, Utc, Weekday};
use serde::Serialize;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::oneshot;

pub const DEFAULT_USAGE_LIMIT_MB: f64 = 500.0;
pub const USAGE_WARNING_RATIO: f64 = 0.80;

/// Fixed UTC+8 offset for Taiwan (Asia/Taipei, no DST).
pub fn taipei_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("valid UTC+8 offset")
}

/// Current Taipei wall-clock time (UTC+8).
pub fn taipei_now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&taipei_offset())
}

/// Current Taipei date (UTC+8).
pub fn taipei_today() -> NaiveDate {
    taipei_now().date_naive()
}

/// Current Taipei timestamp formatted as `YYYY-MM-DDTHH:MM:SS+08:00`.
pub fn taipei_iso_now() -> String {
    taipei_now().format("%Y-%m-%dT%H:%M:%S+08:00").to_string()
}

/// Current Taipei timestamp formatted as `YYYY-MM-DD HH:MM:SS`.
pub fn taipei_human_now() -> String {
    taipei_now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[derive(Clone, Debug, Serialize)]
pub struct MarketSessions {
    pub tw: String,
    pub us: String,
}

/// Check if current Taipei time is inside Taiwan `trading_limits` window (Mon-Fri 08:30-15:00).
pub fn is_tw_trading_limits_window() -> bool {
    let cur = taipei_now();
    if matches!(cur.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let hm = (cur.hour(), cur.minute());
    ((8, 30)..=(15, 0)).contains(&hm)
}

/// Classify Taiwan & US market session labels for the top status bar.
pub fn get_market_sessions() -> MarketSessions {
    let tw_now = taipei_now();
    let tw = if matches!(tw_now.weekday(), Weekday::Sat | Weekday::Sun) {
        "closed"
    } else {
        let hm = (tw_now.hour(), tw_now.minute());
        if ((8, 30)..(9, 0)).contains(&hm) {
            "pre_open"
        } else if ((9, 0)..=(13, 30)).contains(&hm) {
            "intraday"
        } else if hm > (13, 30) && hm <= (14, 30) {
            "after_hours"
        } else {
            "closed"
        }
    };

    // Approximate America/New_York (EST UTC-5 / EDT UTC-4: Mar 2nd Sun - Nov 1st Sun).
    let us_offset_hours = if is_us_dst(tw_now.date_naive()) { -4 } else { -5 };
    let us_tz = FixedOffset::east_opt(us_offset_hours * 3600).expect("valid US offset");
    let us_now = Utc::now().with_timezone(&us_tz);
    let us_hm = (us_now.hour(), us_now.minute());
    let us = match us_now.weekday() {
        Weekday::Sat => "closed",
        Weekday::Sun if us_hm < (20, 0) => "closed",
        Weekday::Sun => "overnight",
        _ => {
            if ((4, 0)..(9, 30)).contains(&us_hm) {
                "pre_market"
            } else if ((9, 30)..(16, 0)).contains(&us_hm) {
                "regular"
            } else if ((16, 0)..(20, 0)).contains(&us_hm) {
                "after_hours"
            } else {
                "overnight"
            }
        }
    };

    MarketSessions {
        tw: tw.to_string(),
        us: us.to_string(),
    }
}

fn is_us_dst(date: NaiveDate) -> bool {
    let m = date.month();
    if !(3..=11).contains(&m) {
        return false;
    }
    if (4..=10).contains(&m) {
        return true;
    }
    // Simple approximation: March >= 10, November < 3
    if m == 3 {
        date.day() >= 10
    } else {
        date.day() < 3
    }
}

/// Resolve the `Dioxus/` crate root directory (works from `Dioxus/`, repo root, or `target/`).
pub fn resolve_dioxus_dir() -> PathBuf {
    if let Ok(cwd) = env::current_dir() {
        if let Some(found) = walk_up_for_dioxus(&cwd) {
            return found;
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            if let Some(found) = walk_up_for_dioxus(parent) {
                return found;
            }
        }
    }
    PathBuf::from(".")
}

fn walk_up_for_dioxus(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    for _ in 0..8 {
        let dir = cur?;
        if dir.join("Cargo.toml").is_file() && dir.join("src").join("backend").is_dir() {
            return Some(dir.to_path_buf());
        }
        let child = dir.join("Dioxus");
        if child.join("Cargo.toml").is_file() && child.join("src").join("backend").is_dir() {
            return Some(child);
        }
        cur = dir.parent();
    }
    None
}

/// Resolve the parent Dahow repository root directory (for locating `tools/shioaji.exe` and root `.env`).
pub fn resolve_repo_root() -> PathBuf {
    let dioxus_dir = resolve_dioxus_dir();
    if let Some(parent) = dioxus_dir.parent() {
        if parent.join("tools").is_dir() || parent.join(".env").is_file() {
            return parent.to_path_buf();
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let mut cur = Some(cwd.as_path());
        for _ in 0..6 {
            if let Some(dir) = cur {
                if dir.join("tools").is_dir() || dir.join(".env").is_file() {
                    return dir.to_path_buf();
                }
                cur = dir.parent();
            }
        }
    }
    dioxus_dir
}

/// Resolve independent Dioxus SQLite database path.
///
/// Priority:
/// 1. `DAHOW_DB_PATH` environment variable
/// 2. `Dioxus/data/dahow.db` (strictly independent from `tauri/` and `backend/`)
pub fn resolve_default_db_path() -> PathBuf {
    if let Ok(p) = env::var("DAHOW_DB_PATH") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    resolve_dioxus_dir().join("data").join("dahow.db")
}

/// Discover root `.env` file (honoring `DAHOW_ENV_FILE` if set).
pub fn resolve_env_file() -> Option<PathBuf> {
    if let Ok(p) = env::var("DAHOW_ENV_FILE") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let root_env = resolve_repo_root().join(".env");
    if root_env.is_file() {
        return Some(root_env);
    }
    let local_env = resolve_dioxus_dir().join(".env");
    if local_env.is_file() {
        return Some(local_env);
    }
    None
}

/// Shioaji credentials kept strictly in-memory and never logged or serialized.
#[derive(Clone)]
pub struct ShioajiCredentials {
    pub api_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for ShioajiCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShioajiCredentials")
            .field("api_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .finish()
    }
}

/// Parse `KEY=VALUE` lines from a `.env` file without mutating process env or logging secrets.
fn parse_dotenv_file(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let mut val = v.trim().to_string();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = val[1..val.len() - 1].to_string();
        }
        if !key.is_empty() {
            map.insert(key.to_string(), val);
        }
    }
    map
}

/// Load Shioaji API key & secret key from process env or root `.env` (strictly never exposed).
pub fn load_shioaji_credentials() -> Option<ShioajiCredentials> {
    let mut api_key = env::var("SJ_API_KEY").unwrap_or_default().trim().to_string();
    let mut secret_key = env::var("SJ_SEC_KEY").unwrap_or_default().trim().to_string();

    if api_key.is_empty() || secret_key.is_empty() {
        if let Some(env_path) = resolve_env_file() {
            let parsed = parse_dotenv_file(&env_path);
            if api_key.is_empty() {
                if let Some(v) = parsed.get("SJ_API_KEY") {
                    api_key = v.trim().to_string();
                }
            }
            if secret_key.is_empty() {
                if let Some(v) = parsed.get("SJ_SEC_KEY") {
                    secret_key = v.trim().to_string();
                }
            }
        }
    }

    if !api_key.is_empty() && !secret_key.is_empty() {
        Some(ShioajiCredentials {
            api_key,
            secret_key,
        })
    } else {
        None
    }
}

pub fn has_shioaji_credentials() -> bool {
    load_shioaji_credentials().is_some()
}

/// Redact any Shioaji secret strings before returning an error message to HTTP callers or UI.
pub fn sanitize_error_message(message: &str) -> String {
    let mut cleaned = message.to_string();
    if let Some(creds) = load_shioaji_credentials() {
        if !creds.api_key.is_empty() && cleaned.contains(&creds.api_key) {
            cleaned = cleaned.replace(&creds.api_key, "[REDACTED]");
        }
        if !creds.secret_key.is_empty() && cleaned.contains(&creds.secret_key) {
            cleaned = cleaned.replace(&creds.secret_key, "[REDACTED]");
        }
    }
    cleaned
}

/// Handle owning an in-process embedded `axum` backend server and its background Tokio runtime.
pub struct EmbeddedBackendHandle {
    pub base_url: String,
    pub token: String,
    pub db_path: PathBuf,
    shutdown_tx: Option<oneshot::Sender<()>>,
    shioaji_client: Arc<shioaji::ReadOnlyShioajiClient>,
    _runtime_thread: Option<std::thread::JoinHandle<()>>,
}

impl EmbeddedBackendHandle {
    /// Start the pure-Rust embedded backend on `127.0.0.1:0` with a random `X-Dahow-Token`.
    pub fn start(db_path: PathBuf) -> Result<Self, String> {
        let token = uuid::Uuid::new_v4().simple().to_string();
        Self::start_with_token(db_path, token)
    }

    /// Start the pure-Rust embedded backend on `127.0.0.1:0` with a specified token.
    pub fn start_with_token(db_path: PathBuf, token: String) -> Result<Self, String> {
        let state = server::AppState::new(db_path.clone(), token.clone())?;
        let shioaji_client = state.shioaji.clone();
        let router = server::build_router(state);

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u16, String>>();
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let thread_handle = std::thread::Builder::new()
            .name("dahow-rust-backend".to_string())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(4)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("建立內嵌後端 Tokio runtime 失敗: {e}")));
                        return;
                    }
                };

                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("綁定 127.0.0.1:0 失敗: {e}")));
                            return;
                        }
                    };
                    let port = match listener.local_addr() {
                        Ok(addr) => addr.port(),
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("讀取本機埠號失敗: {e}")));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(port));

                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async move {
                            let _ = shutdown_rx.await;
                        })
                        .await;
                });
            })
            .map_err(|e| format!("啟動內嵌後端執行緒失敗: {e}"))?;

        let port = ready_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| "等待內嵌純 Rust 後端啟動逾時（10 秒）".to_string())??;

        Ok(Self {
            base_url: format!("http://127.0.0.1:{port}"),
            token,
            db_path,
            shutdown_tx: Some(shutdown_tx),
            shioaji_client,
            _runtime_thread: Some(thread_handle),
        })
    }
}

impl Drop for EmbeddedBackendHandle {
    fn drop(&mut self) {
        self.shioaji_client.shutdown();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}
