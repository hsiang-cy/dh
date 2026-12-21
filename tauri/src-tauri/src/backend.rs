//! Shared Python backend lifecycle manager for Dahow Tauri v2.
//!
//! Responsibilities:
//! - Respect external backend overrides (`DAHOW_BACKEND_URL` / `DAHOW_BACKEND_TOKEN`).
//! - Discover the shared `../backend` project, optional `../flet/.env`, and SQLite DB path.
//! - Spawn `uv run --project <backend_dir> [--env-file <env>] python -m dahow_backend ...`
//!   hidden (`CREATE_NO_WINDOW` on Windows) and attach to a Windows Job Object.
//! - Parse the backend's startup stdout JSON line `{"port": ..., "token": "..."}` and verify
//!   readiness via `GET /api/health`.
//! - Reliably terminate the backend process tree on restart, app exit, or drop.

use std::collections::VecDeque;
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde::{Deserialize, Serialize};

use crate::job_object::{attach_kill_on_close, JobObject};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const HEALTH_POLL_TIMEOUT: Duration = Duration::from_secs(15);
const CONFIG_WAIT_TIMEOUT: Duration = Duration::from_secs(35);
const STDERR_RING_CAPACITY: usize = 25;

/// Backend connection configuration exposed to the `web-ui` frontend via IPC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendConfig {
    pub base_url: String,
    pub token: String,
    pub status: String,
}

#[derive(Debug, Deserialize)]
struct StartupPayload {
    port: u16,
    #[serde(default)]
    token: String,
    #[serde(default)]
    host: Option<String>,
}

struct ManagedChild {
    child: Child,
    job_object: Option<JobObject>,
}

impl ManagedChild {
    fn terminate(mut self) {
        let pid = self.child.id();

        // Dropping the Windows Job Object closes its handle and terminates the entire
        // process tree (`uv.exe` + `python.exe`) atomically via JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
        let had_job = self.job_object.is_some();
        drop(self.job_object.take());

        #[cfg(windows)]
        if !had_job {
            // Fallback when Job Object could not be created/assigned: kill process tree.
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
    lifecycle_lock: Mutex<Option<ManagedChild>>,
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
        let mut child_guard = lock_unpoison(&self.lifecycle_lock);
        self.set_starting();

        // Terminate any previously managed process before starting a new one.
        if let Some(old_child) = child_guard.take() {
            old_child.terminate();
        }

        // 1. Check external backend override first.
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

        // 2. Discover local backend paths and spawn Python backend via `uv`.
        match spawn_and_wait_backend() {
            Ok((managed, base_url, token)) => {
                *child_guard = Some(managed);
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

        let mut result = BackendConfig {
            base_url: cfg.base_url.clone(),
            token: cfg.token.clone(),
            status: cfg.status.clone(),
        };
        let is_external = cfg.is_external;
        drop(cfg);

        // Non-blocking liveness check for managed child process.
        if !is_external && result.status == "running" {
            if let Ok(mut child_guard) = self.lifecycle_lock.try_lock() {
                if let Some(managed) = child_guard.as_mut() {
                    if let Ok(Some(exit_status)) = managed.child.try_wait() {
                        result.status = format!("stopped ({exit_status})");
                        let mut cfg_write = lock_unpoison(&self.config_lock);
                        cfg_write.status.clone_from(&result.status);
                    }
                }
            }
        }

        result
    }

    fn shutdown(&self) {
        let mut child_guard = lock_unpoison(&self.lifecycle_lock);
        if let Some(managed) = child_guard.take() {
            managed.terminate();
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

    /// Launches backend startup on a background thread so the Tauri window opens immediately.
    pub fn start_async(&self) {
        self.inner.set_starting();
        let manager = Arc::clone(&self.inner);
        thread::spawn(move || {
            if let Err(err) = manager.start_or_attach() {
                eprintln!("[dahow-tauri] Backend startup failed: {err}");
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

#[derive(Debug, Clone)]
struct DiscoveredPaths {
    backend_dir: PathBuf,
    env_file: Option<PathBuf>,
    db_path: PathBuf,
}

fn discover_paths() -> Result<DiscoveredPaths, String> {
    let backend_dir = discover_backend_dir()?;
    let workspace_root = backend_dir
        .parent()
        .map_or_else(|| backend_dir.clone(), Path::to_path_buf);

    let env_file = discover_env_file(&workspace_root, &backend_dir);
    let db_path = discover_db_path(&workspace_root, &backend_dir);

    Ok(DiscoveredPaths {
        backend_dir,
        env_file,
        db_path,
    })
}

fn discover_backend_dir() -> Result<PathBuf, String> {
    if let Ok(raw) = env::var("DAHOW_BACKEND_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_dir() {
                return Ok(path);
            }
            return Err(format!(
                "DAHOW_BACKEND_DIR points to a non-existent directory: {}",
                path.display()
            ));
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            roots.push(parent.to_path_buf());
        }
    }

    for start in roots {
        let mut cursor: Option<&Path> = Some(start.as_path());
        for _ in 0..8 {
            let Some(dir) = cursor else { break };
            let candidate = dir.join("backend");
            if candidate.join("pyproject.toml").is_file() {
                return Ok(candidate);
            }
            cursor = dir.parent();
        }
    }

    Err(
        "Could not locate `backend/pyproject.toml`. Set DAHOW_BACKEND_DIR or run from the Dahow workspace."
            .to_string(),
    )
}

fn discover_env_file(workspace_root: &Path, backend_dir: &Path) -> Option<PathBuf> {
    if let Ok(raw) = env::var("DAHOW_ENV_FILE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }

    let flet_env = workspace_root.join("flet").join(".env");
    if flet_env.is_file() {
        return Some(flet_env);
    }

    let backend_env = backend_dir.join(".env");
    if backend_env.is_file() {
        return Some(backend_env);
    }

    None
}

fn discover_db_path(workspace_root: &Path, backend_dir: &Path) -> PathBuf {
    if let Ok(raw) = env::var("DAHOW_DB_PATH") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let flet_dir = workspace_root.join("flet");
    if flet_dir.is_dir() {
        return flet_dir.join("data").join("dahow.db");
    }

    let root_data = workspace_root.join("data");
    if root_data.is_dir() {
        return root_data.join("dahow.db");
    }

    backend_dir.join("data").join("dahow.db")
}

fn build_backend_command(paths: &DiscoveredPaths, uv_bin: &str, requested_port: u16) -> Command {
    let mut cmd = Command::new(uv_bin);
    cmd.arg("run").arg("--project").arg(&paths.backend_dir);

    // Only pass `--env-file` when a `.env` file actually exists so offline mode never fails.
    if let Some(env_file) = &paths.env_file {
        cmd.arg("--env-file").arg(env_file);
    }

    cmd.args([
        "python",
        "-m",
        "dahow_backend",
        "--host",
        "127.0.0.1",
        "--port",
        &requested_port.to_string(),
        "--db-path",
    ])
    .arg(&paths.db_path)
    .env("PYTHONUNBUFFERED", "1")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd
}

fn spawn_and_wait_backend() -> Result<(ManagedChild, String, String), String> {
    let paths = discover_paths()?;
    let uv_bin = env::var("DAHOW_UV_PATH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "uv".to_string());

    let requested_port: u16 = env::var("DAHOW_BACKEND_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(0);

    let mut cmd = build_backend_command(&paths, &uv_bin, requested_port);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn backend via `{uv_bin}`: {e}"))?;

    let job_object = attach_kill_on_close(&child);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture backend stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture backend stderr".to_string())?;

    let (tx, rx) = mpsc::channel::<StartupPayload>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut sent = false;
        for line in reader.lines().map_while(Result::ok) {
            if !sent {
                if let Some(payload) = parse_startup_line(&line) {
                    let _ = tx.send(payload);
                    sent = true;
                }
            }
        }
    });

    let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(
        STDERR_RING_CAPACITY,
    )));
    let stderr_tail_writer = Arc::clone(&stderr_tail);
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            let mut ring = lock_unpoison(&stderr_tail_writer);
            if ring.len() >= STDERR_RING_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(line);
        }
    });

    let mut managed = ManagedChild { child, job_object };
    let payload = match wait_for_startup_payload(&mut managed, &rx, requested_port, &stderr_tail) {
        Ok(payload) => payload,
        Err(err) => {
            managed.terminate();
            return Err(err);
        }
    };

    let host = payload
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("127.0.0.1");
    let base_url = format!("http://{host}:{}", payload.port);

    if let Err(err) = wait_for_health(&mut managed, host, payload.port, &payload.token, &stderr_tail)
    {
        managed.terminate();
        return Err(err);
    }

    Ok((managed, base_url, payload.token))
}

fn wait_for_startup_payload(
    managed: &mut ManagedChild,
    rx: &mpsc::Receiver<StartupPayload>,
    requested_port: u16,
    stderr_tail: &Arc<Mutex<VecDeque<String>>>,
) -> Result<StartupPayload, String> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;

    loop {
        match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(payload) => return Ok(payload),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Fallback health polling if an explicit non-zero port was requested.
                if requested_port != 0 && check_health_host_port("127.0.0.1", requested_port, "") {
                    return Ok(StartupPayload {
                        port: requested_port,
                        token: String::new(),
                        host: Some("127.0.0.1".to_string()),
                    });
                }

                if let Ok(Some(exit_status)) = managed.child.try_wait() {
                    let tail = format_stderr_tail(stderr_tail);
                    return Err(format!("Backend exited early with {exit_status}.{tail}"));
                }

                if Instant::now() >= deadline {
                    let tail = format_stderr_tail(stderr_tail);
                    return Err(format!(
                        "Timed out waiting for backend startup JSON after {}s.{tail}",
                        STARTUP_TIMEOUT.as_secs()
                    ));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if requested_port != 0 && check_health_host_port("127.0.0.1", requested_port, "") {
                    return Ok(StartupPayload {
                        port: requested_port,
                        token: String::new(),
                        host: Some("127.0.0.1".to_string()),
                    });
                }
                let exit_note = managed
                    .child
                    .try_wait()
                    .ok()
                    .flatten()
                    .map_or_else(|| "stdout closed".to_string(), |s| format!("exited with {s}"));
                let tail = format_stderr_tail(stderr_tail);
                return Err(format!(
                    "Backend did not emit startup JSON ({exit_note}).{tail}"
                ));
            }
        }
    }
}

fn wait_for_health(
    managed: &mut ManagedChild,
    host: &str,
    port: u16,
    token: &str,
    stderr_tail: &Arc<Mutex<VecDeque<String>>>,
) -> Result<(), String> {
    let deadline = Instant::now() + HEALTH_POLL_TIMEOUT;
    while Instant::now() < deadline {
        if check_health_host_port(host, port, token) {
            return Ok(());
        }
        if let Ok(Some(exit_status)) = managed.child.try_wait() {
            let tail = format_stderr_tail(stderr_tail);
            return Err(format!(
                "Backend exited with {exit_status} before `/api/health` became ready.{tail}"
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }

    let tail = format_stderr_tail(stderr_tail);
    Err(format!(
        "Backend at http://{host}:{port} did not pass `/api/health` within {}s.{tail}",
        HEALTH_POLL_TIMEOUT.as_secs()
    ))
}

fn format_stderr_tail(ring: &Arc<Mutex<VecDeque<String>>>) -> String {
    let guard = lock_unpoison(ring);
    if guard.is_empty() {
        return String::new();
    }
    let joined = guard.iter().cloned().collect::<Vec<_>>().join(" | ");
    format!(" stderr: {joined}")
}

fn parse_startup_line(line: &str) -> Option<StartupPayload> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let payload: StartupPayload = serde_json::from_str(trimmed).ok()?;
    if payload.port == 0 {
        return None;
    }
    Some(payload)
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

    let mut request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n"
    );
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
    fn parses_valid_startup_json() {
        let payload = parse_startup_line(r#"{"port": 54321, "token": "secret-tok"}"#)
            .expect("should parse valid startup JSON");
        assert_eq!(payload.port, 54321);
        assert_eq!(payload.token, "secret-tok");
        assert_eq!(payload.host, None);
    }

    #[test]
    fn ignores_non_json_or_zero_port_lines() {
        assert!(parse_startup_line("INFO: Uvicorn running on http://127.0.0.1:8000").is_none());
        assert!(parse_startup_line(r#"{"port": 0, "token": "abc"}"#).is_none());
        assert!(parse_startup_line(r#"{"status": "ok"}"#).is_none());
    }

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
        assert!(is_http_200("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"));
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
