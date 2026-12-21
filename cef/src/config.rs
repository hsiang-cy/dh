use std::{
    env,
    path::{Path, PathBuf},
    time::Duration,
};

pub const WINDOW_TITLE: &str = "Dahow — 永豐金交易與行情分析 (CEF)";
pub const WINDOW_WIDTH: i32 = 1440;
pub const WINDOW_HEIGHT: i32 = 900;
const DEFAULT_BACKEND_TIMEOUT_SECS: u64 = 45;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub workspace_root: PathBuf,
    pub backend_project_dir: PathBuf,
    pub env_file: PathBuf,
    pub db_path: PathBuf,
    pub static_dir: PathBuf,
    pub cef_cache_dir: PathBuf,
    pub backend_url: Option<String>,
    pub backend_token: Option<String>,
    pub remote_debugging_port: i32,
    pub backend_timeout: Duration,
    pub window_title: String,
    pub window_width: i32,
    pub window_height: i32,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let workspace_root = discover_workspace_root();

        let backend_project_dir = env_path("DAHOW_BACKEND_DIR")
            .unwrap_or_else(|| workspace_root.join("backend"));
        let env_file = env_path("DAHOW_ENV_FILE")
            .unwrap_or_else(|| workspace_root.join("flet").join(".env"));
        let db_path = env_path("DAHOW_DB_PATH")
            .unwrap_or_else(|| workspace_root.join("flet").join("data").join("dahow.db"));
        let static_dir = env_path("DAHOW_STATIC_DIR")
            .unwrap_or_else(|| workspace_root.join("web-ui").join("dist"));

        let cef_cache_dir = env_path("DAHOW_CEF_CACHE_DIR").unwrap_or_else(|| {
            env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(env::temp_dir)
                .join("Dahow")
                .join("cef-cache")
        });

        let backend_url = non_empty_env("DAHOW_BACKEND_URL");
        let backend_token = non_empty_env("DAHOW_BACKEND_TOKEN");

        let remote_debugging_port = non_empty_env("DAHOW_REMOTE_DEBUGGING_PORT")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&port| (1024..=65535).contains(&port))
            .unwrap_or(0);

        let backend_timeout = non_empty_env("DAHOW_BACKEND_TIMEOUT_SECS")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&secs| secs > 0)
            .map(Duration::from_secs)
            .unwrap_or_else(|| Duration::from_secs(DEFAULT_BACKEND_TIMEOUT_SECS));

        Self {
            workspace_root,
            backend_project_dir,
            env_file,
            db_path,
            static_dir,
            cef_cache_dir,
            backend_url,
            backend_token,
            remote_debugging_port,
            backend_timeout,
            window_title: WINDOW_TITLE.to_string(),
            window_width: WINDOW_WIDTH,
            window_height: WINDOW_HEIGHT,
        }
    }
}

/// Constructs the final browser URL, appending `?token=...` (or `&token=...`) when a non-empty
/// token is provided and no `token=` query parameter is already present.
pub fn build_target_url(base_url: &str, token: Option<&str>) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let Some(token) = token.map(str::trim).filter(|t| !t.is_empty()) else {
        return format!("{trimmed}/");
    };

    if trimmed.contains("token=") {
        return trimmed.to_string();
    }

    if trimmed.contains('?') {
        format!("{trimmed}&token={token}")
    } else {
        format!("{trimmed}/?token={token}")
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_path(name: &str) -> Option<PathBuf> {
    non_empty_env(name).map(PathBuf::from)
}

/// Locates the Dahow repository root containing `backend/`, `flet/`, `web-ui/`, and `cef/`.
fn discover_workspace_root() -> PathBuf {
    if let Some(root) = env_path("DAHOW_ROOT") {
        return root;
    }

    let mut candidates = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
        }
    }

    for start in candidates {
        for ancestor in start.ancestors() {
            if is_workspace_root(ancestor) {
                return ancestor.to_path_buf();
            }
        }
    }

    // Fallback: assume we are invoked from `cef/`
    env::current_dir()
        .ok()
        .and_then(|d| d.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from(".."))
}

fn is_workspace_root(dir: &Path) -> bool {
    let has_cef = dir.join("cef").is_dir();
    let has_sibling =
        dir.join("backend").is_dir() || dir.join("flet").is_dir() || dir.join("web-ui").is_dir();
    has_cef && has_sibling
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_target_url_with_token() {
        assert_eq!(
            build_target_url("http://127.0.0.1:54321", Some("abc123")),
            "http://127.0.0.1:54321/?token=abc123"
        );
        assert_eq!(
            build_target_url("http://127.0.0.1:54321/", Some("abc123")),
            "http://127.0.0.1:54321/?token=abc123"
        );
    }

    #[test]
    fn test_build_target_url_without_token() {
        assert_eq!(
            build_target_url("http://127.0.0.1:54321", None),
            "http://127.0.0.1:54321/"
        );
        assert_eq!(
            build_target_url("http://127.0.0.1:54321", Some("   ")),
            "http://127.0.0.1:54321/"
        );
    }

    #[test]
    fn test_build_target_url_preserves_existing_query() {
        assert_eq!(
            build_target_url("http://127.0.0.1:1420/?mode=dev", Some("tok")),
            "http://127.0.0.1:1420/?mode=dev&token=tok"
        );
        assert_eq!(
            build_target_url("http://127.0.0.1:1420/?token=already", Some("tok")),
            "http://127.0.0.1:1420/?token=already"
        );
    }
}
