//! Configuration, Taipei/US market session helpers, `.env` credential loading,
//! and secret-redaction utilities for the pure-Rust Dahow Tauri backend.

use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, Timelike, Utc, Weekday};
use serde::Serialize;

/// Default Shioaji daily query quota in MB.
pub const DEFAULT_USAGE_LIMIT_MB: f64 = 500.0;
/// Warning / guard threshold (80% of daily quota).
pub const USAGE_WARNING_RATIO: f64 = 0.80;

const TAIPEI_OFFSET_SECS: i32 = 8 * 3600;

/// Shioaji read-only API credentials loaded from process env or `.env`.
/// Never prints raw key values in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct ShioajiCredentials {
    pub api_key: String,
    pub secret_key: String,
}

impl fmt::Debug for ShioajiCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShioajiCredentials")
            .field("api_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .finish()
    }
}

/// Market session status labels exposed to the top status bar.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MarketSessionStatus {
    pub tw: String,
    pub us: String,
}

/// Returns the fixed UTC+8 (`Asia/Taipei`) offset.
pub fn taipei_offset() -> FixedOffset {
    FixedOffset::east_opt(TAIPEI_OFFSET_SECS).expect("valid UTC+8 offset")
}

/// Current time in Taipei (`UTC+8`).
pub fn taipei_now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&taipei_offset())
}

/// Current date in Taipei (`UTC+8`).
pub fn taipei_today() -> NaiveDate {
    taipei_now().date_naive()
}

/// Current Taipei timestamp in ISO-8601 seconds precision (`YYYY-MM-DDTHH:MM:SS+08:00`).
pub fn taipei_now_iso() -> String {
    taipei_now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Current Taipei timestamp formatted as `YYYY-MM-DD HH:MM:SS`.
pub fn taipei_now_display() -> String {
    taipei_now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Current Taipei date formatted as `YYYY-MM-DD`.
pub fn taipei_today_str() -> String {
    taipei_today().format("%Y-%m-%d").to_string()
}

/// Whether the given Taipei timestamp falls inside TW trading-limits query window
/// (Monday–Friday 08:30–15:00 Taipei time).
pub fn is_tw_trading_limits_window_at(now: DateTime<FixedOffset>) -> bool {
    if matches!(now.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let hm = (now.hour(), now.minute());
    ((8, 30)..=(15, 0)).contains(&hm)
}

/// Whether the current Taipei time is inside TW trading-limits query window.
pub fn is_tw_trading_limits_window() -> bool {
    is_tw_trading_limits_window_at(taipei_now())
}

fn classify_tw_session(tw_now: DateTime<FixedOffset>) -> &'static str {
    if matches!(tw_now.weekday(), Weekday::Sat | Weekday::Sun) {
        return "closed";
    }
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
}

/// Computes whether a UTC timestamp falls within US Eastern Daylight Time (EDT, UTC-4):
/// Second Sunday in March at 07:00 UTC (02:00 EST) until First Sunday in November at 06:00 UTC (02:00 EDT).
fn is_us_eastern_dst(utc: DateTime<Utc>) -> bool {
    let year = utc.year();
    let march_1 = NaiveDate::from_ymd_opt(year, 3, 1).expect("valid March 1");
    let march_offset = (7 - march_1.weekday().num_days_from_sunday()) % 7;
    let second_sunday_march = march_1.day() + march_offset + 7;
    let dst_start = NaiveDate::from_ymd_opt(year, 3, second_sunday_march)
        .and_then(|d| d.and_hms_opt(7, 0, 0))
        .expect("valid DST start");

    let nov_1 = NaiveDate::from_ymd_opt(year, 11, 1).expect("valid Nov 1");
    let nov_offset = (7 - nov_1.weekday().num_days_from_sunday()) % 7;
    let first_sunday_nov = nov_1.day() + nov_offset;
    let dst_end = NaiveDate::from_ymd_opt(year, 11, first_sunday_nov)
        .and_then(|d| d.and_hms_opt(6, 0, 0))
        .expect("valid DST end");

    let naive_utc: NaiveDateTime = utc.naive_utc();
    naive_utc >= dst_start && naive_utc < dst_end
}

fn classify_us_session(utc_now: DateTime<Utc>) -> &'static str {
    let offset_secs = if is_us_eastern_dst(utc_now) {
        -4 * 3600
    } else {
        -5 * 3600
    };
    let us_tz = FixedOffset::east_opt(offset_secs).expect("valid US Eastern offset");
    let us_now = utc_now.with_timezone(&us_tz);
    let hm = (us_now.hour(), us_now.minute());

    if us_now.weekday() == Weekday::Sat || (us_now.weekday() == Weekday::Sun && hm < (20, 0)) {
        return "closed";
    }
    if us_now.weekday() == Weekday::Sun {
        return "overnight";
    }
    if ((4, 0)..(9, 30)).contains(&hm) {
        "pre_market"
    } else if ((9, 30)..(16, 0)).contains(&hm) {
        "regular"
    } else if ((16, 0)..(20, 0)).contains(&hm) {
        "after_hours"
    } else {
        "overnight"
    }
}

/// Returns current TW and US market session classifications.
pub fn get_market_sessions() -> MarketSessionStatus {
    let utc = Utc::now();
    let tw = utc.with_timezone(&taipei_offset());
    MarketSessionStatus {
        tw: classify_tw_session(tw).to_string(),
        us: classify_us_session(utc).to_string(),
    }
}

/// Discovers the repository root (the directory containing `tools/` and `tauri/`).
pub fn discover_workspace_root() -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            starts.push(parent.to_path_buf());
        }
    }

    for start in starts {
        let mut cursor: Option<&Path> = Some(start.as_path());
        for _ in 0..8 {
            let Some(dir) = cursor else { break };
            if dir.join("tools").is_dir() && dir.join("tauri").is_dir() {
                return Some(dir.to_path_buf());
            }
            if dir.join("AGENTS.md").is_file() && dir.join("tauri").is_dir() {
                return Some(dir.to_path_buf());
            }
            cursor = dir.parent();
        }
    }
    None
}

/// Discovers the `tauri/` directory (parent of `src-tauri/`).
pub fn discover_tauri_dir() -> PathBuf {
    if let Some(root) = discover_workspace_root() {
        let tauri_dir = root.join("tauri");
        if tauri_dir.is_dir() {
            return tauri_dir;
        }
    }

    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            starts.push(parent.to_path_buf());
        }
    }

    for start in starts {
        let mut cursor: Option<&Path> = Some(start.as_path());
        for _ in 0..8 {
            let Some(dir) = cursor else { break };
            if dir.join("src-tauri").join("Cargo.toml").is_file() {
                return dir.to_path_buf();
            }
            cursor = dir.parent();
        }
    }

    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Resolves the independent SQLite database path for the Tauri app:
/// 1. `DAHOW_DB_PATH` env var if set and non-empty.
/// 2. `<tauri_dir>/data/dahow.db`.
pub fn resolve_default_db_path() -> PathBuf {
    if let Ok(raw) = env::var("DAHOW_DB_PATH") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    discover_tauri_dir().join("data").join("dahow.db")
}

/// Locates the optional `.env` file (`DAHOW_ENV_FILE`, `<workspace_root>/.env`, or `<tauri_dir>/.env`).
pub fn discover_env_file() -> Option<PathBuf> {
    if let Ok(raw) = env::var("DAHOW_ENV_FILE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }

    if let Some(root) = discover_workspace_root() {
        let root_env = root.join(".env");
        if root_env.is_file() {
            return Some(root_env);
        }
    }

    let tauri_env = discover_tauri_dir().join(".env");
    if tauri_env.is_file() {
        return Some(tauri_env);
    }

    None
}

/// Locates the `shioaji.exe` binary (`DAHOW_SHIOAJI_BIN`, `<workspace_root>/tools/shioaji.exe`, or `PATH`).
pub fn discover_shioaji_bin() -> Option<PathBuf> {
    if let Ok(raw) = env::var("DAHOW_SHIOAJI_BIN") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }

    let bin_name = if cfg!(windows) {
        "shioaji.exe"
    } else {
        "shioaji"
    };

    if let Some(root) = discover_workspace_root() {
        let candidate = root.join("tools").join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Parses `SJ_API_KEY` and `SJ_SEC_KEY` from `.env` file text.
pub fn parse_env_credentials(content: &str) -> Option<ShioajiCredentials> {
    let mut api_key: Option<String> = None;
    let mut sec_key: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map_or(line, str::trim);
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = unquote_env_value(val.trim());
        if val.is_empty() {
            continue;
        }
        if key == "SJ_API_KEY" {
            api_key = Some(val);
        } else if key == "SJ_SEC_KEY" {
            sec_key = Some(val);
        }
    }

    match (api_key, sec_key) {
        (Some(k), Some(s)) if !k.is_empty() && !s.is_empty() => Some(ShioajiCredentials {
            api_key: k,
            secret_key: s,
        }),
        _ => None,
    }
}

fn unquote_env_value(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        return raw[1..raw.len() - 1].to_string();
    }
    // Strip trailing inline comment when unquoted (`VALUE # comment`).
    if let Some((before, _)) = raw.split_once(" #") {
        return before.trim().to_string();
    }
    raw.to_string()
}

/// Loads Shioaji read-only credentials from process environment or `.env` file.
pub fn load_shioaji_credentials() -> Option<ShioajiCredentials> {
    let env_api = env::var("SJ_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let env_sec = env::var("SJ_SEC_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let (Some(api_key), Some(secret_key)) = (env_api, env_sec) {
        return Some(ShioajiCredentials {
            api_key,
            secret_key,
        });
    }

    let env_file = discover_env_file()?;
    let text = fs::read_to_string(env_file).ok()?;
    parse_env_credentials(&text)
}

/// Returns true if Shioaji credentials are available from process env or `.env`.
pub fn has_shioaji_credentials() -> bool {
    load_shioaji_credentials().is_some()
}

/// Redacts any configured Shioaji key values from error messages before logging or returning HTTP JSON.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dotenv_credentials_safely() {
        let content = r#"
# comment
SJ_API_KEY="my-test-key"
export SJ_SEC_KEY='my-test-secret'
"#;
        let creds = parse_env_credentials(content).expect("should parse credentials");
        assert_eq!(creds.api_key, "my-test-key");
        assert_eq!(creds.secret_key, "my-test-secret");
        let debug = format!("{creds:?}");
        assert!(!debug.contains("my-test-key"));
        assert!(!debug.contains("my-test-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn returns_none_when_credentials_incomplete() {
        assert!(parse_env_credentials("SJ_API_KEY=only-key\n").is_none());
        assert!(parse_env_credentials("").is_none());
    }

    #[test]
    fn market_sessions_return_valid_labels() {
        let sessions = get_market_sessions();
        assert!(["pre_open", "intraday", "after_hours", "closed"].contains(&sessions.tw.as_str()));
        assert!(
            ["pre_market", "regular", "after_hours", "overnight", "closed"]
                .contains(&sessions.us.as_str())
        );
    }
}
