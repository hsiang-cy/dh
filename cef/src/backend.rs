use crate::config::{build_target_url, AppConfig};
use serde::Deserialize;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Instant,
};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct BackendStartup {
    pub port: u16,
    #[serde(default)]
    pub token: String,
}

/// Attempts to parse a backend startup JSON line such as `{"port": 54321, "token": "..."}`.
/// Non-JSON log lines emitted before startup are ignored by returning `None`.
pub fn parse_startup_line(line: &str) -> Option<BackendStartup> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let parsed: BackendStartup = serde_json::from_str(trimmed).ok()?;
    if parsed.port == 0 {
        return None;
    }
    Some(parsed)
}

/// Manages either an external `DAHOW_BACKEND_URL` connection or a locally spawned Python backend
/// process bound to a Windows Job Object so no orphan `uv`/`python` process leaks on exit or crash.
pub struct BackendProcess {
    target_url: String,
    child: Option<Child>,
    #[cfg(target_os = "windows")]
    job: Option<win_job::JobObject>,
}

impl BackendProcess {
    pub fn start_or_attach(config: &AppConfig) -> Result<Self, String> {
        if let Some(url) = &config.backend_url {
            let target_url = build_target_url(url, config.backend_token.as_deref());
            eprintln!("[dahow-cef] Attaching to external backend URL: {url}");
            return Ok(Self {
                target_url,
                child: None,
                #[cfg(target_os = "windows")]
                job: None,
            });
        }

        Self::spawn_local_backend(config)
    }

    pub fn target_url(&self) -> &str {
        &self.target_url
    }

    fn spawn_local_backend(config: &AppConfig) -> Result<Self, String> {
        if !config.backend_project_dir.exists() {
            return Err(format!(
                "找不到共用的 Python 後端目錄: {}（請先確認 backend/ 已建立，或設定 DAHOW_BACKEND_URL）",
                config.backend_project_dir.display()
            ));
        }

        let mut cmd = Command::new("uv");
        cmd.arg("run")
            .arg("--project")
            .arg(&config.backend_project_dir);

        if config.env_file.is_file() {
            cmd.arg("--env-file").arg(&config.env_file);
        } else {
            eprintln!(
                "[dahow-cef] Note: env file not found ({}), starting backend without --env-file",
                config.env_file.display()
            );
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
        .arg(&config.db_path)
        .arg("--static-dir")
        .arg(&config.static_dir)
        .current_dir(&config.workspace_root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        eprintln!(
            "[dahow-cef] Spawning Python backend via uv (project={}, db={}, static={})",
            config.backend_project_dir.display(),
            config.db_path.display(),
            config.static_dir.display()
        );

        let mut child = cmd.spawn().map_err(|err| {
            format!("無法啟動共用 Python 後端 (`uv run ... python -m dahow_backend`): {err}")
        })?;

        #[cfg(target_os = "windows")]
        let job = match win_job::JobObject::create_kill_on_close() {
            Ok(job) => {
                if let Err(err) = job.assign_child(&child) {
                    eprintln!("[dahow-cef] Warning: failed to assign backend to Job Object: {err}");
                    None
                } else {
                    Some(job)
                }
            }
            Err(err) => {
                eprintln!("[dahow-cef] Warning: failed to create Windows Job Object: {err}");
                None
            }
        };

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "無法擷取後端標準輸出 (stdout)".to_string())?;
        let stderr = child.stderr.take();

        // Drain stderr continuously in the background so the child never blocks on pipe buffers.
        if let Some(stderr) = stderr {
            thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    eprintln!("[dahow-backend] {line}");
                }
            });
        }

        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            let mut found = false;
            for line in reader.lines().map_while(Result::ok) {
                if !found {
                    if parse_startup_line(&line).is_some() {
                        found = true;
                    }
                    let _ = tx.send(line);
                } else {
                    // Continue draining stdout after startup so the child never blocks.
                    eprintln!("[dahow-backend:out] {line}");
                }
            }
        });

        let deadline = Instant::now() + config.backend_timeout;
        let startup = loop {
            let now = Instant::now();
            if now >= deadline {
                let mut guard = Self {
                    target_url: String::new(),
                    child: Some(child),
                    #[cfg(target_os = "windows")]
                    job,
                };
                guard.shutdown();
                return Err(format!(
                    "等待 Python 後端啟動逾時（超過 {} 秒未收到 {{\"port\", \"token\"}} JSON）",
                    config.backend_timeout.as_secs()
                ));
            }

            let wait_slice = (deadline - now).min(std::time::Duration::from_millis(200));
            match rx.recv_timeout(wait_slice) {
                Ok(line) => {
                    if let Some(info) = parse_startup_line(&line) {
                        break info;
                    }
                    eprintln!("[dahow-backend:init] {line}");
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        return Err(format!(
                            "Python 後端在啟動完成前即結束（exit status: {status}）"
                        ));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = child
                        .wait()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|_| "unknown".to_string());
                    return Err(format!(
                        "Python 後端 stdout 已關閉且未輸出啟動資訊（exit status: {status}）"
                    ));
                }
            }
        };

        let base_url = format!("http://127.0.0.1:{}", startup.port);
        let target_url = build_target_url(&base_url, Some(&startup.token));
        eprintln!("[dahow-cef] Backend ready on {base_url}");

        Ok(Self {
            target_url,
            child: Some(child),
            #[cfg(target_os = "windows")]
            job,
        })
    }

    pub fn shutdown(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(job) = self.job.take() {
            job.terminate();
        }

        if let Some(mut child) = self.child.take() {
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            eprintln!("[dahow-cef] Local Python backend process terminated.");
        }
    }
}

impl Drop for BackendProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::{
        mem::{size_of, zeroed},
        os::windows::io::AsRawHandle,
        process::Child,
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
    };

    pub struct JobObject {
        handle: HANDLE,
    }

    impl JobObject {
        pub fn create_kill_on_close() -> Result<Self, String> {
            // SAFETY: Standard Win32 Job Object creation with null security attributes & name.
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return Err(format!(
                    "CreateJobObjectW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            // SAFETY: `info` is valid for `size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()` bytes.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };

            if ok == 0 {
                let err = std::io::Error::last_os_error();
                unsafe {
                    CloseHandle(handle);
                }
                return Err(format!("SetInformationJobObject failed: {err}"));
            }

            Ok(Self { handle })
        }

        pub fn assign_child(&self, child: &Child) -> Result<(), String> {
            let process_handle = child.as_raw_handle() as HANDLE;
            // SAFETY: Both `self.handle` and `process_handle` are valid live Windows handles.
            let ok = unsafe { AssignProcessToJobObject(self.handle, process_handle) };
            if ok == 0 {
                return Err(format!(
                    "AssignProcessToJobObject failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }

        pub fn terminate(mut self) {
            if !self.handle.is_null() {
                // SAFETY: Valid Job Object handle; kills all processes inside the job tree.
                unsafe {
                    let _ = TerminateJobObject(self.handle, 0);
                    CloseHandle(self.handle);
                }
                self.handle = ptr::null_mut();
            }
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: Closing the handle triggers `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_startup_line_valid() {
        let info = parse_startup_line(r#"{"port": 51234, "token": "secret-token"}"#).unwrap();
        assert_eq!(info.port, 51234);
        assert_eq!(info.token, "secret-token");
    }

    #[test]
    fn test_parse_startup_line_with_extra_fields() {
        let info = parse_startup_line(
            r#"  {"host": "127.0.0.1", "port": 8080, "token": "tok", "status": "ok"}  "#,
        )
        .unwrap();
        assert_eq!(info.port, 8080);
        assert_eq!(info.token, "tok");
    }

    #[test]
    fn test_parse_startup_line_ignores_non_json_or_zero_port() {
        assert!(parse_startup_line("INFO: Starting uvicorn...").is_none());
        assert!(parse_startup_line(r#"{"port": 0, "token": "abc"}"#).is_none());
        assert!(parse_startup_line("").is_none());
    }
}
