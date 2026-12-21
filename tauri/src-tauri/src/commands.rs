//! Tauri IPC commands exposed to the shared `web-ui` React + Astryx frontend.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::backend::{BackendConfig, BackendState};

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Returns the active backend connection info (`{ baseUrl, token, status }`).
/// Waits briefly if initial backend startup is still in progress.
#[tauri::command]
pub async fn get_backend_config(state: State<'_, BackendState>) -> Result<BackendConfig, String> {
    let backend = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || backend.get_config())
        .await
        .map_err(|e| format!("Failed to join backend config task: {e}"))
}

/// Restarts the embedded pure-Rust backend server and returns the updated config.
#[tauri::command]
pub async fn restart_backend(state: State<'_, BackendState>) -> Result<BackendConfig, String> {
    let backend = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || backend.restart())
        .await
        .map_err(|e| format!("Failed to join backend restart task: {e}"))?
}

/// Opens a native save-file dialog and writes `content` as UTF-8 with BOM (`utf-8-sig`)
/// so Microsoft Excel on Windows opens Traditional Chinese CSV files without garbled text.
///
/// Returns `Ok(Some(saved_path))` on save, or `Ok(None)` if the user cancels the dialog.
#[tauri::command]
pub async fn save_csv_file(
    app: AppHandle,
    filename: String,
    content: String,
) -> Result<Option<String>, String> {
    let safe_name = sanitize_csv_filename(&filename);

    tauri::async_runtime::spawn_blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_title("匯出 CSV 檔案")
            .set_file_name(&safe_name)
            .add_filter("CSV 檔案 (*.csv)", &["csv"])
            .blocking_save_file();

        let Some(file_path) = picked else {
            return Ok(None);
        };

        let path = file_path
            .into_path()
            .map_err(|e| format!("Invalid save file path: {e}"))?;

        write_utf8_bom_csv(&path, &content)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| format!("Failed to join CSV export task: {e}"))?
}

fn sanitize_csv_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw)
        .trim();

    let cleaned: String = base
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        })
        .collect();

    let cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ');
    if cleaned.is_empty() {
        return "dahow_export.csv".to_string();
    }

    if Path::new(cleaned)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        cleaned.to_string()
    } else {
        format!("{cleaned}.csv")
    }
}

fn write_utf8_bom_csv(path: &Path, content: &str) -> Result<(), String> {
    let mut file =
        File::create(path).map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
    file.write_all(&UTF8_BOM)
        .map_err(|e| format!("Failed to write UTF-8 BOM to {}: {e}", path.display()))?;
    let body = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    file.write_all(body.as_bytes())
        .map_err(|e| format!("Failed to write CSV content to {}: {e}", path.display()))?;
    file.flush()
        .map_err(|e| format!("Failed to flush {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_csv_filenames() {
        assert_eq!(sanitize_csv_filename("realized_pnl"), "realized_pnl.csv");
        assert_eq!(sanitize_csv_filename("report.CSV"), "report.CSV");
        assert_eq!(
            sanitize_csv_filename("../../evil:name?.csv"),
            "evilname.csv"
        );
        assert_eq!(sanitize_csv_filename("   "), "dahow_export.csv");
    }

    #[test]
    fn writes_single_utf8_bom_csv() {
        let mut temp_path = std::env::temp_dir();
        temp_path.push(format!("dahow_tauri_test_{}.csv", std::process::id()));

        write_utf8_bom_csv(&temp_path, "\u{FEFF}代碼,名稱\n2330,台積電\n")
            .expect("write_utf8_bom_csv");

        let bytes = std::fs::read(&temp_path).expect("read written CSV");
        let _ = std::fs::remove_file(&temp_path);

        assert!(bytes.starts_with(&UTF8_BOM));
        assert_eq!(&bytes[3..], "代碼,名稱\n2330,台積電\n".as_bytes());
    }
}
