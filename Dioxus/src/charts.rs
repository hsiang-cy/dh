//! Pure inline `<svg>` charts rendered crisply in Dioxus Native (Blitz / usvg / Vello).
//!
//! Strictly follows Taiwan stock colors: Red (`#dc2626`) = positive/up, Green (`#16a34a`) = negative/down.

use crate::api::{IndustryGroupItem, KbarPoint, MonthlyPnlItem};
use crate::format::{fmt_money, fmt_pct, fmt_price};
use dioxus::prelude::*;

const UP_FILL: &str = "#ef4444";
const UP_STROKE: &str = "#b91c1c";
const DOWN_FILL: &str = "#16a34a";
const DOWN_STROKE: &str = "#166534";
const GRID_COLOR: &str = "#e2e8f0";
const AXIS_COLOR: &str = "#94a3b8";
const TEXT_COLOR: &str = "#475569";
const CUM_LINE_COLOR: &str = "#1d4ed8";
const VWAP_COLOR: &str = "#d97706";
const SVG_FONT: &str = "Microsoft JhengHei UI, Consolas, sans-serif";

/// 1. Monthly P&L Bar Chart (Red positive / Green negative bars + Cumulative P&L line).
#[component]
pub fn MonthlyPnlChart(items: Vec<MonthlyPnlItem>) -> Element {
    if items.is_empty() {
        return rsx! {
            div { class: "chart-empty", "尚無月度已實現損益資料（請先執行增量同步或調整篩選）" }
        };
    }

    // Display oldest -> newest left to right (take latest 18 months for readability)
    let mut ordered = items;
    ordered.sort_by(|a, b| a.month.cmp(&b.month));
    if ordered.len() > 18 {
        let skip = ordered.len() - 18;
        ordered = ordered.into_iter().skip(skip).collect();
    }

    let width: f64 = 780.0;
    let height: f64 = 280.0;
    let pad_l: f64 = 74.0;
    let pad_r: f64 = 24.0;
    let pad_t: f64 = 26.0;
    let pad_b: f64 = 42.0;
    let plot_w = width - pad_l - pad_r;
    let plot_h = height - pad_t - pad_b;

    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    for item in &ordered {
        min_v = min_v.min(item.pnl).min(item.cum_pnl);
        max_v = max_v.max(item.pnl).max(item.cum_pnl);
    }
    if (max_v - min_v).abs() < 1.0 {
        max_v += 1000.0;
        min_v -= 1000.0;
    }
    let span = (max_v - min_v) * 1.12;
    let y_max = max_v + span * 0.06;
    let y_min = min_v - span * 0.06;
    let y_span = (y_max - y_min).max(1.0);

    let to_y = |v: f64| -> f64 { pad_t + ((y_max - v) / y_span) * plot_h };
    let zero_y = to_y(0.0);

    let count = ordered.len().max(1);
    let step = plot_w / count as f64;
    let bar_w = (step * 0.58).clamp(10.0, 36.0);

    let grid_ticks: Vec<(f64, String)> = (0..=4)
        .map(|i| {
            let v = y_max - (y_span * i as f64 / 4.0);
            (to_y(v), fmt_money(v, false))
        })
        .collect();

    let mut cum_points = String::new();
    let mut bars = Vec::with_capacity(ordered.len());
    for (idx, item) in ordered.iter().enumerate() {
        let cx = pad_l + step * (idx as f64 + 0.5);
        let bx = cx - bar_w / 2.0;
        let val_y = to_y(item.pnl);
        let (ry, rh, fill, stroke) = if item.pnl >= 0.0 {
            (val_y, (zero_y - val_y).max(2.0), UP_FILL, UP_STROKE)
        } else {
            (zero_y, (val_y - zero_y).max(2.0), DOWN_FILL, DOWN_STROKE)
        };
        let label_y = if item.pnl >= 0.0 {
            (ry - 5.0).max(12.0)
        } else {
            (ry + rh + 12.0).min(height - pad_b + 12.0)
        };
        let cy = to_y(item.cum_pnl);
        if !cum_points.is_empty() {
            cum_points.push(' ');
        }
        cum_points.push_str(&format!("{cx:.1},{cy:.1}"));

        let short_month = item
            .month
            .strip_prefix("20")
            .unwrap_or(&item.month)
            .to_string();
        let short_val = format_compact_twd(item.pnl);
        bars.push((cx, bx, ry, rh, fill, stroke, label_y, short_month, short_val, cy));
    }

    let chart_key = format!(
        "monthly-{}-{:.0}-{:.0}",
        ordered.len(),
        ordered.first().map(|x| x.pnl).unwrap_or(0.0),
        ordered.last().map(|x| x.cum_pnl).unwrap_or(0.0)
    );

    rsx! {
        div { class: "chart-box",
            div { class: "chart-legend",
                span { class: "legend-item",
                    span { class: "legend-dot dot-up" }
                    "單月獲利（紅）"
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-down" }
                    "單月虧損（綠）"
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-blue" }
                    "累計損益曲線"
                }
            }
            svg {
                key: "{chart_key}",
                xmlns: "http://www.w3.org/2000/svg",
                width: "{width}",
                height: "{height}",
                view_box: "0 0 {width} {height}",
                // Background
                rect { x: "0", y: "0", width: "{width}", height: "{height}", fill: "#ffffff", rx: "8" }
                // Horizontal gridlines + Y labels
                for (gy, label) in grid_ticks {
                    line {
                        x1: "{pad_l:.1}",
                        y1: "{gy:.1}",
                        x2: "{width - pad_r:.1}",
                        y2: "{gy:.1}",
                        stroke: "{GRID_COLOR}",
                        stroke_width: "1",
                    }
                    text {
                        x: "{pad_l - 8.0:.1}",
                        y: "{gy + 4.0:.1}",
                        fill: "{TEXT_COLOR}",
                        font_size: "11",
                        font_family: "{SVG_FONT}",
                        text_anchor: "end",
                        "{label}"
                    }
                }
                // Zero baseline
                line {
                    x1: "{pad_l:.1}",
                    y1: "{zero_y:.1}",
                    x2: "{width - pad_r:.1}",
                    y2: "{zero_y:.1}",
                    stroke: "{AXIS_COLOR}",
                    stroke_width: "1.4",
                }
                // Monthly bars
                for (cx, bx, ry, rh, fill, stroke, label_y, short_month, short_val, _cy) in bars.iter() {
                    rect {
                        x: "{bx:.1}",
                        y: "{ry:.1}",
                        width: "{bar_w:.1}",
                        height: "{rh:.1}",
                        fill: "{fill}",
                        stroke: "{stroke}",
                        stroke_width: "0.8",
                        rx: "3",
                    }
                    text {
                        x: "{cx:.1}",
                        y: "{label_y:.1}",
                        fill: "{stroke}",
                        font_size: "10",
                        font_family: "{SVG_FONT}",
                        text_anchor: "middle",
                        "{short_val}"
                    }
                    text {
                        x: "{cx:.1}",
                        y: "{height - 14.0:.1}",
                        fill: "{TEXT_COLOR}",
                        font_size: "10",
                        font_family: "{SVG_FONT}",
                        text_anchor: "middle",
                        "{short_month}"
                    }
                }
                // Cumulative P&L line
                polyline {
                    points: "{cum_points}",
                    fill: "none",
                    stroke: "{CUM_LINE_COLOR}",
                    stroke_width: "2",
                }
                for (cx, _, _, _, _, _, _, _, _, cy) in bars.iter() {
                    circle {
                        cx: "{cx:.1}",
                        cy: "{cy:.1}",
                        r: "3",
                        fill: "{CUM_LINE_COLOR}",
                    }
                }
            }
        }
    }
}

/// 2. K-bar Candlestick + Volume SVG Chart (Taiwan Red=Up / Green=Down + optional VWAP).
#[component]
pub fn KbarCandlestickChart(code: String, interval: String, bars: Vec<KbarPoint>) -> Element {
    if bars.is_empty() {
        return rsx! {
            div { class: "chart-empty", "尚無 K 線資料（請輸入代碼並點擊查詢 K 線）" }
        };
    }

    // Show up to the latest 90 bars so candlesticks remain crisp in SVG
    let visible: Vec<KbarPoint> = if bars.len() > 90 {
        bars[bars.len() - 90..].to_vec()
    } else {
        bars
    };

    let width: f64 = 820.0;
    let height: f64 = 360.0;
    let pad_l: f64 = 66.0;
    let pad_r: f64 = 20.0;
    let pad_t: f64 = 22.0;
    let price_h: f64 = 216.0;
    let gap_h: f64 = 18.0;
    let vol_t = pad_t + price_h + gap_h;
    let vol_h: f64 = 68.0;
    let plot_w = width - pad_l - pad_r;

    let mut p_min = f64::INFINITY;
    let mut p_max = f64::NEG_INFINITY;
    let mut max_vol: i64 = 1;
    for b in &visible {
        if b.low > 0.0 {
            p_min = p_min.min(b.low);
        }
        if b.high > 0.0 {
            p_max = p_max.max(b.high);
        }
        max_vol = max_vol.max(b.volume);
    }
    if !p_min.is_finite() || !p_max.is_finite() {
        p_min = 0.0;
        p_max = 100.0;
    }
    if (p_max - p_min).abs() < 0.01 {
        p_max += 1.0;
        p_min = (p_min - 1.0).max(0.0);
    }
    let p_pad = (p_max - p_min) * 0.06;
    let hi = p_max + p_pad;
    let lo = (p_min - p_pad).max(0.0);
    let p_span = (hi - lo).max(0.01);

    let price_y = |p: f64| -> f64 { pad_t + ((hi - p) / p_span) * price_h };
    let vol_y = |v: i64| -> f64 {
        let ratio = (v.max(0) as f64 / max_vol as f64).clamp(0.0, 1.0);
        vol_t + vol_h * (1.0 - ratio)
    };

    let n = visible.len().max(1);
    let step = plot_w / n as f64;
    let candle_w = (step * 0.65).clamp(2.5, 14.0);

    let y_ticks: Vec<(f64, String)> = (0..=4)
        .map(|i| {
            let v = hi - (p_span * i as f64 / 4.0);
            (price_y(v), fmt_price(v))
        })
        .collect();

    let mut vwap_points = String::new();
    let label_every = (n / 6).max(1);
    let mut x_labels: Vec<(f64, String)> = Vec::new();
    let mut candle_draw = Vec::with_capacity(visible.len());

    for (idx, b) in visible.iter().enumerate() {
        let cx = pad_l + step * (idx as f64 + 0.5);
        let up = b.close >= b.open;
        let fill = if up { UP_FILL } else { DOWN_FILL };
        let stroke = if up { UP_STROKE } else { DOWN_STROKE };
        let y_high = price_y(b.high);
        let y_low = price_y(b.low);
        let y_open = price_y(b.open);
        let y_close = price_y(b.close);
        let body_y = y_open.min(y_close);
        let body_h = (y_open - y_close).abs().max(1.5);
        let vy = vol_y(b.volume);
        let vh = (vol_t + vol_h - vy).max(1.0);

        if let Some(vw) = b.vwap {
            if vw > 0.0 && vw.is_finite() {
                if !vwap_points.is_empty() {
                    vwap_points.push(' ');
                }
                vwap_points.push_str(&format!("{cx:.1},{:.1}", price_y(vw)));
            }
        }

        if idx % label_every == 0 || idx == n - 1 {
            let short_ts = shorten_ts(&b.display_ts());
            x_labels.push((cx, short_ts));
        }

        candle_draw.push((
            cx,
            cx - candle_w / 2.0,
            y_high,
            y_low,
            body_y,
            body_h,
            vy,
            vh,
            fill,
            stroke,
        ));
    }

    let chart_key = format!(
        "kbar-{}-{}-{}-{:.2}",
        code,
        interval,
        visible.len(),
        visible.last().map(|x| x.close).unwrap_or(0.0)
    );

    rsx! {
        div { class: "chart-box",
            div { class: "chart-legend",
                span { class: "legend-item",
                    strong { "{code} ({interval})" }
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-up" }
                    "紅 K（收 >= 開）"
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-down" }
                    "綠 K（收 < 開）"
                }
                if !vwap_points.is_empty() {
                    span { class: "legend-item",
                        span { class: "legend-dot dot-amber" }
                        "VWAP"
                    }
                }
                span { class: "legend-item muted", "顯示最近 {visible.len()} 根" }
            }
            svg {
                key: "{chart_key}",
                xmlns: "http://www.w3.org/2000/svg",
                width: "{width}",
                height: "{height}",
                view_box: "0 0 {width} {height}",
                rect { x: "0", y: "0", width: "{width}", height: "{height}", fill: "#ffffff", rx: "8" }
                // Price panel horizontal gridlines
                for (gy, label) in y_ticks {
                    line {
                        x1: "{pad_l:.1}",
                        y1: "{gy:.1}",
                        x2: "{width - pad_r:.1}",
                        y2: "{gy:.1}",
                        stroke: "{GRID_COLOR}",
                        stroke_width: "1",
                    }
                    text {
                        x: "{pad_l - 8.0:.1}",
                        y: "{gy + 4.0:.1}",
                        fill: "{TEXT_COLOR}",
                        font_size: "11",
                        font_family: "{SVG_FONT}",
                        text_anchor: "end",
                        "{label}"
                    }
                }
                // Divider between Price and Volume panels
                line {
                    x1: "{pad_l:.1}",
                    y1: "{vol_t:.1}",
                    x2: "{width - pad_r:.1}",
                    y2: "{vol_t:.1}",
                    stroke: "{GRID_COLOR}",
                    stroke_width: "1",
                }
                text {
                    x: "{pad_l - 8.0:.1}",
                    y: "{vol_t + 12.0:.1}",
                    fill: "{TEXT_COLOR}",
                    font_size: "10",
                    font_family: "{SVG_FONT}",
                    text_anchor: "end",
                    "量 {max_vol}"
                }
                // Candlesticks + Volume bars
                for (cx, bx, y_high, y_low, body_y, body_h, vy, vh, fill, stroke) in candle_draw {
                    line {
                        x1: "{cx:.1}",
                        y1: "{y_high:.1}",
                        x2: "{cx:.1}",
                        y2: "{y_low:.1}",
                        stroke: "{stroke}",
                        stroke_width: "1.2",
                    }
                    rect {
                        x: "{bx:.1}",
                        y: "{body_y:.1}",
                        width: "{candle_w:.1}",
                        height: "{body_h:.1}",
                        fill: "{fill}",
                        stroke: "{stroke}",
                        stroke_width: "0.7",
                    }
                    rect {
                        x: "{bx:.1}",
                        y: "{vy:.1}",
                        width: "{candle_w:.1}",
                        height: "{vh:.1}",
                        fill: "{fill}",
                        fill_opacity: "0.45",
                    }
                }
                // VWAP overlay
                if !vwap_points.is_empty() {
                    polyline {
                        points: "{vwap_points}",
                        fill: "none",
                        stroke: "{VWAP_COLOR}",
                        stroke_width: "1.8",
                    }
                }
                // X axis timestamps
                for (lx, label) in x_labels {
                    text {
                        x: "{lx:.1}",
                        y: "{height - 10.0:.1}",
                        fill: "{TEXT_COLOR}",
                        font_size: "10",
                        font_family: "{SVG_FONT}",
                        text_anchor: "middle",
                        "{label}"
                    }
                }
            }
        }
    }
}

/// 3. Index / Industry Weight & Contribution Horizontal Bar Chart (Red up / Green down).
#[component]
pub fn IndustryWeightBarChart(index_code: String, groups: Vec<IndustryGroupItem>) -> Element {
    if groups.is_empty() {
        return rsx! {
            div { class: "chart-empty", "尚無 {index_code} 產業結構資料（請點擊重新整理大盤結構）" }
        };
    }

    // Sort by absolute weight or points contribution (show top 16 industries cleanly)
    let mut ranked = groups;
    ranked.sort_by(|a, b| {
        b.reference_weight_ppm
            .cmp(&a.reference_weight_ppm)
            .then_with(|| {
                b.points
                    .abs()
                    .partial_cmp(&a.points.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    ranked.truncate(16);

    let max_weight = ranked
        .iter()
        .map(IndustryGroupItem::weight_pct)
        .fold(1.0_f64, f64::max);

    let row_h: f64 = 26.0;
    let pad_t: f64 = 18.0;
    let pad_b: f64 = 16.0;
    let width: f64 = 780.0;
    let height: f64 = pad_t + pad_b + ranked.len() as f64 * row_h;
    let name_x: f64 = 128.0;
    let bar_x: f64 = 138.0;
    let bar_max_w: f64 = 410.0;

    let chart_key = format!(
        "ind-{}-{}-{:.2}",
        index_code,
        ranked.len(),
        ranked.first().map(|x| x.points).unwrap_or(0.0)
    );

    let rows: Vec<_> = ranked
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let y = pad_t + i as f64 * row_h;
            let w_pct = g.weight_pct();
            let bw = ((w_pct / max_weight) * bar_max_w).max(3.0);
            let (fill, text_color) = if g.weighted_pct_chg > 0.0001 || g.points > 0.0001 {
                (UP_FILL, UP_STROKE)
            } else if g.weighted_pct_chg < -0.0001 || g.points < -0.0001 {
                (DOWN_FILL, DOWN_STROKE)
            } else {
                ("#94a3b8", "#475569")
            };
            let label = format!(
                "權重 {:.2}% | 成交 {:.1}% | {} | {:+.2}點 ({}/{})",
                w_pct,
                g.amount_share_pct(),
                fmt_pct(g.weighted_pct_chg, true),
                g.points,
                g.advance_count,
                g.decline_count
            );
            (y, g.name.clone(), bw, fill, text_color, label)
        })
        .collect();

    rsx! {
        div { class: "chart-box",
            div { class: "chart-legend",
                span { class: "legend-item",
                    strong { "{index_code} 前 {ranked.len()} 大權重產業（條長 = 權重%，色別 = 漲跌）" }
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-up" }
                    "類股上漲（紅）"
                }
                span { class: "legend-item",
                    span { class: "legend-dot dot-down" }
                    "類股下跌（綠）"
                }
            }
            svg {
                key: "{chart_key}",
                xmlns: "http://www.w3.org/2000/svg",
                width: "{width}",
                height: "{height}",
                view_box: "0 0 {width} {height}",
                rect { x: "0", y: "0", width: "{width}", height: "{height}", fill: "#ffffff", rx: "8" }
                for (y, name, bw, fill, text_color, label) in rows {
                    text {
                        x: "{name_x:.1}",
                        y: "{y + 15.0:.1}",
                        fill: "#1e293b",
                        font_size: "12",
                        font_family: "{SVG_FONT}",
                        text_anchor: "end",
                        "{name}"
                    }
                    rect {
                        x: "{bar_x:.1}",
                        y: "{y + 3.0:.1}",
                        width: "{bar_max_w:.1}",
                        height: "16",
                        fill: "#f1f5f9",
                        rx: "4",
                    }
                    rect {
                        x: "{bar_x:.1}",
                        y: "{y + 3.0:.1}",
                        width: "{bw:.1}",
                        height: "16",
                        fill: "{fill}",
                        rx: "4",
                    }
                    text {
                        x: "{bar_x + bar_max_w + 10.0:.1}",
                        y: "{y + 15.0:.1}",
                        fill: "{text_color}",
                        font_size: "11",
                        font_family: "{SVG_FONT}",
                        text_anchor: "start",
                        "{label}"
                    }
                }
            }
        }
    }
}

fn format_compact_twd(val: f64) -> String {
    let abs = val.abs();
    if abs >= 1_000_000.0 {
        format!("{:+.1}M", val / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:+.1}萬", val / 10_000.0)
    } else {
        format!("{:+.0}", val)
    }
}

fn shorten_ts(ts: &str) -> String {
    if ts.len() >= 16 {
        // e.g. "2026-12-21T09:15:00" -> "12-21 09:15"
        let clean = ts.replace('T', " ");
        clean.chars().skip(5).take(11).collect()
    } else if ts.len() >= 10 {
        ts.chars().skip(5).take(5).collect()
    } else {
        ts.to_string()
    }
}
