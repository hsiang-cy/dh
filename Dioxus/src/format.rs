//! Formatting, Taiwan stock color semantics (紅漲/紅賺, 綠跌/綠賠), date helpers, and CSV export.

use chrono::{Datelike, Duration, Local};
use std::fs;
use std::path::PathBuf;

/// Taiwan stock P&L CSS class: red for positive gain/up, green for negative loss/down.
pub fn pnl_class(val: f64) -> &'static str {
    if val > 0.000_01 {
        "tw-up"
    } else if val < -0.000_01 {
        "tw-down"
    } else {
        "tw-flat"
    }
}

/// Taiwan stock P&L pill CSS class (background + border + text).
pub fn pnl_pill_class(val: f64) -> &'static str {
    if val > 0.000_01 {
        "pill pill-up"
    } else if val < -0.000_01 {
        "pill pill-down"
    } else {
        "pill pill-neutral"
    }
}

/// Format an integer with comma separators.
pub fn fmt_int(val: i64) -> String {
    let neg = val < 0;
    let digits = val.unsigned_abs().to_string();
    let grouped = group_thousands(&digits);
    if neg {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// Format TWD money rounded to whole dollars with thousands separators.
pub fn fmt_money(val: f64, signed: bool) -> String {
    if !val.is_finite() {
        return "—".to_string();
    }
    let rounded = val.round() as i64;
    let grouped = group_thousands(&rounded.unsigned_abs().to_string());
    if rounded > 0 {
        if signed {
            format!("+{grouped}")
        } else {
            grouped
        }
    } else if rounded < 0 {
        format!("-{grouped}")
    } else {
        "0".to_string()
    }
}

/// Format optional TWD money.
pub fn fmt_opt_money(val: Option<f64>, signed: bool) -> String {
    match val {
        Some(v) if v.is_finite() => fmt_money(v, signed),
        _ => "—".to_string(),
    }
}

/// Format decimal price cleanly (2 decimal places).
pub fn fmt_price(val: f64) -> String {
    if !val.is_finite() {
        return "—".to_string();
    }
    format!("{val:.2}")
}

/// Format optional price.
pub fn fmt_opt_price(val: Option<f64>) -> String {
    match val {
        Some(v) if v.is_finite() => fmt_price(v),
        _ => "—".to_string(),
    }
}

/// Format percentage with optional leading `+`.
pub fn fmt_pct(val: f64, signed: bool) -> String {
    if !val.is_finite() {
        return "—".to_string();
    }
    if signed {
        format!("{val:+.2}%")
    } else {
        format!("{val:.2}%")
    }
}

/// Format optional percentage.
pub fn fmt_opt_pct(val: Option<f64>, signed: bool) -> String {
    match val {
        Some(v) if v.is_finite() => fmt_pct(v, signed),
        _ => "—".to_string(),
    }
}

/// Format large amount in 億元 (hundred millions) for Taiwan market turnover.
pub fn fmt_yi(val: f64) -> String {
    if !val.is_finite() {
        return "—".to_string();
    }
    format!("{:.2} 億", val / 1e8)
}

/// Format shares with exact integer count and approximate lots hint.
pub fn fmt_shares(shares: i64) -> String {
    let base = fmt_int(shares);
    if shares >= 1000 && shares % 1000 == 0 {
        format!("{base} 股 ({} 張)", shares / 1000)
    } else {
        format!("{base} 股")
    }
}

fn group_thousands(digits: &str) -> String {
    let bytes = digits.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Current local date as `YYYY-MM-DD`.
pub fn today_ymd() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// Date N days ago as `YYYY-MM-DD`.
pub fn days_ago_ymd(days: i64) -> String {
    (Local::now() - Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

/// Start of current calendar year as `YYYY-01-01`.
pub fn ytd_start_ymd() -> String {
    format!("{:04}-01-01", Local::now().year())
}

/// Build UTF-8 with BOM (`utf-8-sig`) CSV bytes compatible with Excel on Windows.
pub fn build_csv_utf8_sig(headers: &[&str], rows: &[Vec<String>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    // UTF-8 BOM for Excel Traditional Chinese compatibility
    out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    write_csv_row(&mut out, headers.iter().copied());
    for row in rows {
        write_csv_row(&mut out, row.iter().map(String::as_str));
    }
    out
}

fn write_csv_row<'a>(out: &mut Vec<u8>, cols: impl Iterator<Item = &'a str>) {
    let mut first = true;
    for cell in cols {
        if !first {
            out.push(b',');
        }
        first = false;
        let needs_quote = cell.contains(',')
            || cell.contains('"')
            || cell.contains('\n')
            || cell.contains('\r');
        if needs_quote {
            out.push(b'"');
            for ch in cell.chars() {
                if ch == '"' {
                    out.push(b'"');
                }
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            out.push(b'"');
        } else {
            out.extend_from_slice(cell.as_bytes());
        }
    }
    out.extend_from_slice(b"\r\n");
}

/// Export CSV via native Windows Save Dialog (`rfd`), or fallback to timestamped `exports/` folder.
pub async fn export_csv_file(
    prefix: &str,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
) -> Result<PathBuf, String> {
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let default_name = format!("dahow_{prefix}_{ts}.csv");
    let header_refs: Vec<&str> = headers.iter().map(String::as_str).collect();
    let payload = build_csv_utf8_sig(&header_refs, &rows);

    let chosen = tokio::task::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("CSV (UTF-8 BOM)", &["csv"])
            .save_file()
    })
    .await
    .map_err(|e| format!("存檔對話框啟動失敗: {e}"))?;

    let path = match chosen {
        Some(p) => p,
        None => {
            // User cancelled dialog — inform caller cleanly without erroring harshly
            return Err("已取消匯出".to_string());
        }
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("建立目錄失敗: {e}"))?;
    }
    fs::write(&path, payload).map_err(|e| format!("寫入 CSV 失敗: {e}"))?;
    Ok(path)
}

/// Export CSV directly into a timestamped `exports/` folder (no dialog).
#[allow(dead_code)]
pub fn export_csv_auto(
    prefix: &str,
    headers: &[&str],
    rows: &[Vec<String>],
) -> Result<PathBuf, String> {
    let dir = PathBuf::from("exports");
    fs::create_dir_all(&dir).map_err(|e| format!("建立 exports/ 失敗: {e}"))?;
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let path = dir.join(format!("dahow_{prefix}_{ts}.csv"));
    let payload = build_csv_utf8_sig(headers, rows);
    fs::write(&path, payload).map_err(|e| format!("寫入 CSV 失敗: {e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taiwan_stock_color_semantics() {
        assert_eq!(pnl_class(1200.0), "tw-up");
        assert_eq!(pnl_class(-350.0), "tw-down");
        assert_eq!(pnl_class(0.0), "tw-flat");
    }

    #[test]
    fn money_and_shares_formatting() {
        assert_eq!(fmt_money(123456.4, true), "+123,456");
        assert_eq!(fmt_money(-9876.6, true), "-9,877");
        assert_eq!(fmt_pct(5.55, true), "+5.55%");
        assert_eq!(fmt_shares(2000), "2,000 股 (2 張)");
        assert_eq!(fmt_shares(350), "350 股");
    }

    #[test]
    fn csv_has_utf8_bom_and_proper_escaping() {
        let bytes = build_csv_utf8_sig(
            &["代碼", "備註"],
            &[vec!["2330".into(), "台積電, \"核心\"".into()]],
        );
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let body = std::str::from_utf8(&bytes[3..]).unwrap();
        assert!(body.contains("代碼,備註\r\n"));
        assert!(body.contains("2330,\"台積電, \"\"核心\"\"\"\r\n"));
    }
}
