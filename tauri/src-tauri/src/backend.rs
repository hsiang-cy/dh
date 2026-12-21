//! Pure-Rust embedded backend lifecycle manager for Dahow Tauri v2.
//!
//! Responsibilities:
//! - Honor explicit external backend override (`DAHOW_BACKEND_URL` / `DAHOW_BACKEND_TOKEN`) if set.
//! - Otherwise launch the in-process pure-Rust `axum` HTTP + SSE server backed by
//!   independent local SQLite WAL (`tauri/data/dahow.db`), `DuckDB` 2.0.1, and strictly
//!   read-only `shioaji.exe` management — with ZERO Python / `uv` dependency.
//! - Cleanly shut down the embedded server, streaming hub, and any `shioaji.exe` child process
//!   on restart, app exit, or drop.

use std::env;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::config::resolve_default_db_path;
use crate::server::{start_server, AppState};

const CONFIG_WAIT_TIMEOUT: Duration = Duration::from_secs(30);

/// Backend connection configuration exposed to the `web-ui` frontend via IPC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendConfig {
    pub base_url: String,
    pub token: String,
    pub status: String,
}

struct RunningEmbeddedServer {
    state: AppState,
    shutdown_tx: Option<oneshot::Sender<()>>,
    runtime_thread: Option<thread::JoinHandle<()>>,
}

impl RunningEmbeddedServer {
    fn shutdown(mut self) {
        self.state.shutdown();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.runtime_thread.take() {
            let _ = handle.join();
        }
    }
}

struct ConfigInner {
    base_url: String,
    token: String,
    status: String,
    starting: bool,
    is_external: bool,
}

impl Default for ConfigInner {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            token: String::new(),
            status: "stopped".to_string(),
            starting: false,
            is_external: false,
        }
    }
}

struct BackendManager {
    lifecycle_lock: Mutex<Option<RunningEmbeddedServer>>,
    config_lock: Mutex<ConfigInner>,
    config_ready: Condvar,
}

impl BackendManager {
    fn new() -> Self {
        Self {
            lifecycle_lock: Mutex::new(None),
            config_lock: Mutex::new(ConfigInner::default()),
            config_ready: Condvar::new(),
        }
    }

    fn set_starting(&self) {
        let mut cfg = lock_unpoison(&self.config_lock);
        cfg.starting = true;
        cfg.status = "starting".to_string();
    }

    fn finish_config(&self, base_url: String, token: String, status: String, is_external: bool) {
        let mut cfg = lock_unpoison(&self.config_lock);
        cfg.base_url = base_url;
        cfg.token = token;
        cfg.status = status;
        cfg.starting = false;
        cfg.is_external = is_external;
        self.config_ready.notify_all();
    }

    fn start_or_attach(&self) -> Result<BackendConfig, String> {
        let mut server_guard = lock_unpoison(&self.lifecycle_lock);
        self.set_starting();

        if let Some(old_server) = server_guard.take() {
            old_server.shutdown();
        }

        // 1. Honor explicit external backend override if set.
        if let Ok(raw_url) = env::var("DAHOW_BACKEND_URL") {
            let trimmed = raw_url.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() {
                let token = env::var("DAHOW_BACKEND_TOKEN").unwrap_or_default();
                let healthy = check_health_url(&trimmed, &token);
                let status = if healthy {
                    "external".to_string()
                } else {
                    "external_starting".to_string()
                };
                self.finish_config(trimmed.clone(), token.clone(), status.clone(), true);
                return Ok(BackendConfig {
                    base_url: trimmed,
                    token,
                    status,
                });
            }
        }

        // 2. Start embedded pure-Rust Axum server in-process.
        match spawn_embedded_server() {
            Ok((running, base_url, token)) => {
                *server_guard = Some(running);
                let status = "running".to_string();
                self.finish_config(base_url.clone(), token.clone(), status.clone(), false);
                Ok(BackendConfig {
                    base_url,
                    token,
                    status,
                })
            }
            Err(err) => {
                let status = format!("error: {err}");
                self.finish_config(String::new(), String::new(), status, false);
                Err(err)
            }
        }
    }

    fn get_config(&self) -> BackendConfig {
        let deadline = Instant::now() + CONFIG_WAIT_TIMEOUT;
        let mut cfg = lock_unpoison(&self.config_lock);
        while cfg.starting {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, timeout_res) = match self.config_ready.wait_timeout(cfg, remaining) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            cfg = guard;
            if timeout_res.timed_out() {
                break;
            }
        }

        BackendConfig {
            base_url: cfg.base_url.clone(),
            token: cfg.token.clone(),
            status: cfg.status.clone(),
        }
    }

    fn shutdown(&self) {
        let mut server_guard = lock_unpoison(&self.lifecycle_lock);
        if let Some(running) = server_guard.take() {
            running.shutdown();
        }
        let mut cfg = lock_unpoison(&self.config_lock);
        if !cfg.is_external {
            cfg.status = "stopped".to_string();
            cfg.starting = false;
        }
        self.config_ready.notify_all();
    }
}

impl Drop for BackendManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Thread-safe handle stored in Tauri managed state.
#[derive(Clone)]
pub struct BackendState {
    inner: Arc<BackendManager>,
}

impl BackendState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(BackendManager::new()),
        }
    }

    /// Launches embedded backend startup on a background thread so the Tauri window opens immediately.
    pub fn start_async(&self) {
        self.inner.set_starting();
        let manager = Arc::clone(&self.inner);
        thread::spawn(move || {
            if let Err(err) = manager.start_or_attach() {
                eprintln!("[dahow-tauri] Embedded backend startup failed: {err}");
            }
        });
    }

    pub fn get_config(&self) -> BackendConfig {
        self.inner.get_config()
    }

    pub fn restart(&self) -> Result<BackendConfig, String> {
        self.inner.start_or_attach()
    }

    pub fn shutdown(&self) {
        self.inner.shutdown();
    }
}

impl Default for BackendState {
    fn default() -> Self {
        Self::new()
    }
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn resolve_token() -> String {
    if let Ok(raw) = env::var("DAHOW_BACKEND_TOKEN") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn spawn_embedded_server() -> Result<(RunningEmbeddedServer, String, String), String> {
    let db_path = resolve_default_db_path();
    let token = resolve_token();
    let requested_port: u16 = env::var("DAHOW_BACKEND_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(0);

    let state =
        AppState::new(db_path, token.clone()).map_err(|e| format!("SQLite 初始化失敗：{e}"))?;
    let state_for_thread = state.clone();

    let (ready_tx, ready_rx) =
        std::sync::mpsc::channel::<Result<(SocketAddr, oneshot::Sender<()>), String>>();

    let runtime_thread = thread::Builder::new()
        .name("dahow-rust-backend".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("建立 Tokio runtime 失敗：{err}")));
                    return;
                }
            };

            rt.block_on(async move {
                match start_server(state_for_thread, requested_port).await {
                    Ok((addr, shutdown_tx, handle)) => {
                        let _ = ready_tx.send(Ok((addr, shutdown_tx)));
                        let _ = handle.await;
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                    }
                }
            });
        })
        .map_err(|e| format!("建立後端執行緒失敗：{e}"))?;

    let (addr, shutdown_tx) = ready_rx
        .recv_timeout(Duration::from_secs(15))
        .map_err(|e| format!("等待內嵌 Rust 後端啟動逾時：{e}"))??;

    let base_url = format!("http://{addr}");
    let running = RunningEmbeddedServer {
        state,
        shutdown_tx: Some(shutdown_tx),
        runtime_thread: Some(runtime_thread),
    };

    Ok((running, base_url, token))
}

fn check_health_url(base_url: &str, token: &str) -> bool {
    let Some((host, port)) = parse_http_host_port(base_url) else {
        return false;
    };
    check_health_host_port(&host, port, token)
}

fn parse_http_host_port(url: &str) -> Option<(String, u16)> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let authority = rest.split('/').next()?;
    let (host, port_str) = authority.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port))
}

fn check_health_host_port(host: &str, port: u16, token: &str) -> bool {
    let connect_host = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    };
    let Ok(addr) = format!("{connect_host}:{port}").parse::<SocketAddr>() else {
        return false;
    };

    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));

    let mut request =
        format!("GET /api/health HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    if !token.is_empty() {
        request.push_str("X-Dahow-Token: ");
        request.push_str(token);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");

    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }

    let mut buf = [0_u8; 256];
    let Ok(bytes_read) = stream.read(&mut buf) else {
        return false;
    };
    if bytes_read == 0 {
        return false;
    }

    let head = String::from_utf8_lossy(&buf[..bytes_read]);
    is_http_200(&head)
}

fn is_http_200(response_head: &str) -> bool {
    let Some(status_line) = response_head.lines().next() else {
        return false;
    };
    status_line.starts_with("HTTP/1.") && status_line.contains(" 200")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_host_and_port() {
        assert_eq!(
            parse_http_host_port("http://127.0.0.1:8765"),
            Some(("127.0.0.1".to_string(), 8765))
        );
        assert_eq!(
            parse_http_host_port("http://localhost:5173/api"),
            Some(("localhost".to_string(), 5173))
        );
        assert_eq!(parse_http_host_port("invalid"), None);
    }

    #[test]
    fn detects_http_200_status_line() {
        assert!(is_http_200(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
        ));
        assert!(!is_http_200("HTTP/1.1 503 Service Unavailable\r\n"));
        assert!(!is_http_200(""));
    }

    #[test]
    fn backend_config_serializes_camel_case() {
        let cfg = BackendConfig {
            base_url: "http://127.0.0.1:12345".to_string(),
            token: "tok".to_string(),
            status: "running".to_string(),
        };
        let json = serde_json::to_string(&cfg).expect("serialize BackendConfig");
        assert!(json.contains("\"baseUrl\":\"http://127.0.0.1:12345\""));
        assert!(json.contains("\"token\":\"tok\""));
        assert!(json.contains("\"status\":\"running\""));
    }
}
