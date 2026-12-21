//! Embedded pure-Rust backend launcher (ZERO Python / ZERO `uv` dependency).
//!
//! - If `DAHOW_BACKEND_URL` is explicitly set, attaches directly to that external URL
//!   (with optional `DAHOW_BACKEND_TOKEN`).
//! - Otherwise, launches the self-contained pure-Rust `axum`, SQLite WAL (`Dioxus/data/dahow.db`),
//!   and DuckDB 2.0.1 backend **in-process** on a background Tokio runtime bound to `127.0.0.1:0`
//!   with a random `X-Dahow-Token`, and cleans up any managed `shioaji.exe` on `Drop`.

use crate::backend::{resolve_default_db_path, EmbeddedBackendHandle};
use std::env;

#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub base_url: String,
    pub token: String,
    pub spawned_by_app: bool,
    pub startup_note: String,
}

/// Holds the lifecycle of the in-process pure-Rust backend (or external attachment).
pub struct BackendProcessGuard {
    pub config: BackendConfig,
    _embedded: Option<EmbeddedBackendHandle>,
}

impl BackendProcessGuard {
    /// Connect to an external backend via `DAHOW_BACKEND_URL` or launch the in-process pure-Rust backend.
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
                    _embedded: None,
                };
            }
        }

        let db_path = resolve_default_db_path();
        match EmbeddedBackendHandle::start(db_path) {
            Ok(handle) => {
                let base_url = handle.base_url.clone();
                let token = handle.token.clone();
                let resolved_db = handle.db_path.display().to_string();
                Self {
                    config: BackendConfig {
                        base_url: base_url.clone(),
                        token,
                        spawned_by_app: true,
                        startup_note: format!(
                            "已內嵌啟動純 Rust 後端 {base_url}（DB：{resolved_db}）"
                        ),
                    },
                    _embedded: Some(handle),
                }
            }
            Err(err) => Self {
                config: BackendConfig {
                    base_url: "http://127.0.0.1:8765".to_string(),
                    token: env::var("DAHOW_BACKEND_TOKEN").unwrap_or_default(),
                    spawned_by_app: false,
                    startup_note: format!("內嵌純 Rust 後端啟動失敗：{err}"),
                },
                _embedded: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_db_path_targets_dioxus_data_directory() {
        // Ensure default path points into Dioxus/data/dahow.db (independent from root data/)
        if env::var("DAHOW_DB_PATH").is_err() {
            let p = resolve_default_db_path();
            assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("dahow.db"));
            assert_eq!(
                p.parent().and_then(|d| d.file_name()).and_then(|s| s.to_str()),
                Some("data")
            );
        }
    }
}
