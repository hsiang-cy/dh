//! Shared Python backend daemon process manager.
//!
//! - If `DAHOW_BACKEND_URL` is set, attaches directly to that running backend (with optional `DAHOW_BACKEND_TOKEN`).
//! - Otherwise, auto-spawns `uv run --project ../backend [--env-file ../.env] python -m dahow_backend
//!   --host 127.0.0.1 --port 0 --db-path ../data/dahow.db` with `CREATE_NO_WINDOW` on Windows,
//!   parses the flushed startup JSON line `{"port": ..., "token": "..."}`, and binds the child to a
//!   Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `Drop` guard so no orphan Python process remains.

use serde::Deserialize;
use std::env;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub base_url: String,
    pub token: String,
    pub spawned_by_app: bool,
    pub startup_note: String,
}

#[derive(Debug, Deserialize)]
struct StartupLine {
    port: u16,
    #[serde(default)]
    token: String,
}

/// Holds the lifecycle of an auto-spawned Python backend daemon (if any).
pub struct BackendProcessGuard {
    pub config: BackendConfig,
    child: Option<Child>,
    #[cfg(windows)]
    job_handle: Option<windows_sys::Win32::Foundation::HANDLE>,
}

impl BackendProcessGuard {
    /// Connect to an existing backend via environment variables or auto-spawn the local Python daemon.
    pub fn start_or_attach() -> Self {
        if let Ok(url) = env::var("DAHOW_BACKEND_URL") {
            let trimmed = url.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() {
                let token = env::var("DAHOW_BACKEND_TOKEN").unwrap_or_default();
                return Self {
                    config: BackendConfig {
                        base_url: trimmed.clone(),
                        token,
                        spawned_by_app: false,
                        startup_note: format!("已連線外部後端 {trimmed}"),
                    },
                    child: None,
                    #[cfg(windows)]
                    job_handle: None,
                };
            }
        }

        match Self::spawn_local_backend() {
            Ok(guard) => guard,
            Err(err) => Self {
                config: BackendConfig {
                    base_url: "http://127.0.0.1:8765".to_string(),
                    token: env::var("DAHOW_BACKEND_TOKEN").unwrap_or_default(),
                    spawned_by_app: false,
                    startup_note: format!("後端自動啟動失敗（離線待命）：{err}"),
                },
                child: None,
                #[cfg(windows)]
                job_handle: None,
            },
        }
    }

    fn spawn_local_backend() -> Result<Self, String> {
        let root = resolve_repo_root();
        let backend_dir = root.join("backend");
        if !backend_dir.exists() {
            return Err(format!(
                "找不到共用後端目錄 {}（可設定 DAHOW_BACKEND_URL 連線既有服務）",
                backend_dir.display()
            ));
        }

        let env_file = env::var("DAHOW_ENV_FILE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| {
                let root_env = root.join(".env");
                root_env.is_file().then_some(root_env)
            })
            .or_else(|| {
                let backend_env = backend_dir.join(".env");
                backend_env.is_file().then_some(backend_env)
            });
        let db_path = env::var("DAHOW_DB_PATH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("data").join("dahow.db"));

        let mut cmd = Command::new("uv");
        cmd.arg("run").arg("--project").arg(&backend_dir);
        if let Some(env_path) = &env_file {
            cmd.arg("--env-file").arg(env_path);
        }
        cmd.args([
            "python",
            "-m",
            "dahow_backend",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--db-path",
        ])
        .arg(&db_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("無法執行 uv 啟動 dahow_backend: {e}"))?;

        #[cfg(windows)]
        let job_handle = attach_windows_job(&child);

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "無法擷取 dahow_backend stdout".to_string())?;

        // Parse startup JSON line `{"port": ..., "token": "..."}` with timeout, then keep
        // draining stdout in the background so the OS pipe buffer never fills up on long runs.
        let (tx, rx) = mpsc::channel::<Result<StartupLine, String>>();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            let mut sent = false;
            for line_res in reader.lines() {
                match line_res {
                    Ok(line) => {
                        if !sent {
                            let trimmed = line.trim();
                            if trimmed.starts_with('{') && trimmed.contains("\"port\"") {
                                if let Ok(parsed) = serde_json::from_str::<StartupLine>(trimmed) {
                                    let _ = tx.send(Ok(parsed));
                                    sent = true;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if !sent {
                            let _ = tx.send(Err(format!("讀取後端 stdout 失敗: {e}")));
                        }
                        return;
                    }
                }
            }
            if !sent {
                let _ = tx.send(Err("後端行程在輸出 port/token JSON 前即結束".to_string()));
            }
        });

        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(info)) => {
                let base_url = format!("http://127.0.0.1:{}", info.port);
                Ok(Self {
                    config: BackendConfig {
                        base_url: base_url.clone(),
                        token: info.token,
                        spawned_by_app: true,
                        startup_note: format!("已自動啟動本機後端 {base_url}"),
                    },
                    child: Some(child),
                    #[cfg(windows)]
                    job_handle,
                })
            }
            Ok(Err(err)) => {
                let _ = child.kill();
                let _ = child.wait();
                #[cfg(windows)]
                close_job_handle(job_handle);
                Err(err)
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                #[cfg(windows)]
                close_job_handle(job_handle);
                Err("等待 dahow_backend 啟動逾時（20 秒）".to_string())
            }
        }
    }
}

impl Drop for BackendProcessGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        {
            close_job_handle(self.job_handle.take());
        }
    }
}

/// Resolve the parent Dahow repository directory (works whether launched from `Dioxus/` or repo root or `target/`).
fn resolve_repo_root() -> PathBuf {
    if let Ok(cwd) = env::current_dir() {
        if let Some(found) = walk_up_for_repo(&cwd) {
            return found;
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            if let Some(found) = walk_up_for_repo(parent) {
                return found;
            }
        }
    }
    PathBuf::from("..")
}

fn walk_up_for_repo(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    for _ in 0..6 {
        let dir = current?;
        if dir.join("backend").is_dir() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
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
    // kills the entire `uv` -> `python` process tree when our handle closes or app exits.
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

#[cfg(windows)]
fn close_job_handle(handle: Option<windows_sys::Win32::Foundation::HANDLE>) {
    if let Some(h) = handle {
        if !h.is_null() {
            // SAFETY: Handle was returned by CreateJobObjectW and owned exclusively here.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn startup_reader_parses_json_and_continues_draining() {
        let fake_stdout =
            b"booting...\n{\"port\": 18765, \"token\": \"abc123\"}\nINFO: GET /api/health 200\nINFO: GET /api/meta 200\n";
        let reader = BufReader::new(Cursor::new(fake_stdout.as_slice()));
        let mut parsed: Option<StartupLine> = None;
        let mut total_lines = 0usize;
        for line in reader.lines().map_while(Result::ok) {
            total_lines += 1;
            if parsed.is_none() {
                let trimmed = line.trim();
                if trimmed.starts_with('{') && trimmed.contains("\"port\"") {
                    if let Ok(info) = serde_json::from_str::<StartupLine>(trimmed) {
                        parsed = Some(info);
                    }
                }
            }
        }
        let info = parsed.expect("should parse startup JSON");
        assert_eq!(info.port, 18765);
        assert_eq!(info.token, "abc123");
        assert_eq!(total_lines, 4, "must drain remaining stdout lines after startup JSON");
    }
}
