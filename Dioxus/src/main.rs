//! Dahow — 永豐金證券唯讀交易與行情分析 (Dioxus Native 0.7.10 / Blitz + WGPU, Zero WebView).
//!
//! Strict rules:
//! - Pure Dioxus Native (`dioxus = { version = "0.7.10", features = ["native"] }`) — NO WebView/WebView2.
//! - Strictly READ-ONLY UI (no order placement or trading actions).
//! - Strictly ZERO win-rate metrics anywhere.
//! - Taiwan stock color semantics: Red = gain/up, Green = loss/down.

mod api;
mod backend;
mod backend_proc;
mod charts;
mod format;
mod views;

use api::{ApiClient, HealthResponse, MetaResponse, SyncJobRequest, SyncProgressPayload};
use backend_proc::{BackendConfig, BackendProcessGuard};
use dioxus::native::{Config, LogicalSize, WindowAttributes};
use dioxus::prelude::*;
use format::{days_ago_ymd, fmt_int, fmt_opt_money, today_ymd, ytd_start_ymd};
use std::sync::OnceLock;
use views::live_stream::LiveStreamView;
use views::market::MarketView;
use views::overview::OverviewView;
use views::positions::PositionsView;
use views::realized::RealizedView;
use views::risk_chips::RiskChipsView;
use views::sql_studio::SqlStudioView;
use views::stock_kbar::StockKbarView;
use views::AppTab;

const APP_CSS: &str = include_str!("styles.css");

static BACKEND_CFG: OnceLock<BackendConfig> = OnceLock::new();

fn main() {
    // Launch the self-contained in-process pure-Rust backend (or attach via DAHOW_BACKEND_URL).
    // The guard remains alive for the full lifetime of `main()` and cleans up any managed shioaji.exe on Drop.
    let _backend_guard = BackendProcessGuard::start_or_attach();
    let _ = BACKEND_CFG.set(_backend_guard.config.clone());

    let window_attrs = WindowAttributes::default()
        .with_title("Dahow — 永豐金證券唯讀分析 (Dioxus Native)")
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(1024.0, 700.0));

    let cfg = Config::new().with_window_attributes(window_attrs);
    dioxus::native::launch_cfg(app, vec![], vec![Box::new(cfg)]);
}

fn app() -> Element {
    let backend_cfg = BACKEND_CFG.get().cloned().unwrap_or(BackendConfig {
        base_url: "http://127.0.0.1:8765".to_string(),
        token: String::new(),
        spawned_by_app: false,
        startup_note: "使用預設本機位址".to_string(),
    });

    let api = use_hook(|| ApiClient::new(backend_cfg.base_url.clone(), backend_cfg.token.clone()));

    let mut active_tab = use_signal(|| AppTab::Overview);
    let mut refresh_nonce = use_signal(|| 0u64);

    // Health & Meta state
    let mut health = use_signal(|| None::<HealthResponse>);
    let mut meta = use_signal(MetaResponse::default);
    let mut online = use_signal(|| false);
    let mut status_msg = use_signal(|| backend_cfg.startup_note.clone());

    // Sidebar incremental sync controls
    let mut sync_begin = use_signal(|| days_ago_ymd(90));
    let mut sync_end = use_signal(today_ymd);
    let mut fetch_details = use_signal(|| true);
    let mut force_resync = use_signal(|| false);
    let mut syncing = use_signal(|| false);
    let mut active_job_id = use_signal(|| None::<String>);
    let mut sync_progress = use_signal(|| 0.0_f64);
    let mut sync_message = use_signal(String::new);
    let mut confirm_clear = use_signal(|| false);

    // Initial + refreshed health/meta loader
    let api_meta = api.clone();
    use_effect(move || {
        let _tick = refresh_nonce();
        let client = api_meta.clone();
        spawn(async move {
            let (h_res, m_res) = tokio::join!(client.health(), client.meta());
            match h_res {
                Ok(h) => {
                    online.set(true);
                    health.set(Some(h));
                }
                Err(e) => {
                    online.set(false);
                    status_msg.set(format!("離線待命：{e}"));
                }
            }
            if let Ok(m) = m_res {
                meta.set(m);
            }
        });
    });

    let start_sync = {
        let client = api.clone();
        move |scopes: Vec<String>, label: String| {
            let client = client.clone();
            let req = SyncJobRequest {
                begin_date: sync_begin(),
                end_date: sync_end(),
                fetch_details: fetch_details(),
                force: force_resync(),
                scopes,
            };
            spawn(async move {
                syncing.set(true);
                sync_progress.set(0.05);
                sync_message.set(format!("啟動同步：{label}..."));
                match client.start_sync_job(&req).await {
                    Ok(started) => {
                        let job_id = started.job_id.clone();
                        active_job_id.set(Some(job_id.clone()));
                        let stream_res = client
                            .stream_sync_job(&job_id, |frame| {
                                match frame.event.as_str() {
                                    "progress" => {
                                        if let Ok(p) =
                                            serde_json::from_str::<SyncProgressPayload>(&frame.data)
                                        {
                                            sync_progress.set(p.fraction.clamp(0.0, 1.0));
                                            sync_message.set(p.message);
                                        }
                                        true
                                    }
                                    "done" => {
                                        sync_progress.set(1.0);
                                        sync_message.set(format!("✓ {label} 同步完成"));
                                        false
                                    }
                                    "error" => {
                                        sync_message.set(format!("同步錯誤：{}", frame.data));
                                        false
                                    }
                                    _ => true,
                                }
                            })
                            .await;
                        if let Err(e) = stream_res {
                            sync_message.set(format!("進度串流中斷：{e}"));
                        }
                        active_job_id.set(None);
                        refresh_nonce += 1;
                    }
                    Err(e) => {
                        sync_message.set(format!("啟動同步失敗：{e}"));
                    }
                }
                syncing.set(false);
            });
        }
    };

    let m = meta();
    let usage_limit = if m.usage_limit_mb > 0.0 {
        m.usage_limit_mb
    } else {
        500.0
    };
    let usage_pct = ((m.usage_mb / usage_limit) * 100.0).clamp(0.0, 100.0);
    let quota_warn = usage_pct >= 80.0;
    let h_opt = health();

    let api_cancel = api.clone();
    let api_clear = api.clone();

    let run_full_sync = start_sync.clone();
    let run_acct_sync = start_sync.clone();
    let run_reg_sync = start_sync.clone();
    let run_idx_sync = start_sync.clone();
    let run_dq_sync = start_sync;

    rsx! {
        style { "{APP_CSS}" }
        div { class: "app-shell",
            // Left Persistent Sidebar
            aside { class: "sidebar",
                div { class: "brand-box",
                    div { class: "brand-title", "Dahow 永豐金分析" }
                    div { class: "brand-sub", "Dioxus Native 0.7 • 無 WebView • 嚴格唯讀" }
                    div { class: "chip-row",
                        span { class: "pill pill-brand", "唯讀模式" }
                        if online() {
                            span { class: "pill pill-brand",
                                if backend_cfg.spawned_by_app { "本機託管已連線" } else { "外部後端已連線" }
                            }
                        } else {
                            span { class: "pill pill-warn", "離線模式" }
                        }
                    }
                }

                // 8 Unified Navigation Tabs
                nav { class: "nav-list",
                    for tab in AppTab::ALL {
                        button {
                            key: "{tab.title()}",
                            class: if active_tab() == tab { "nav-btn nav-btn-active" } else { "nav-btn" },
                            onclick: move |_| active_tab.set(tab),
                            "{tab.title()}"
                        }
                    }
                }

                // Quota Meter (500MB daily limit)
                div { class: "side-section",
                    div { class: "side-heading",
                        span { "API 每日查詢配額" }
                        span { class: "mono", "{m.usage_mb:.1} / {usage_limit:.0} MB" }
                    }
                    div { class: "quota-track",
                        div {
                            class: if quota_warn { "quota-fill-warn" } else { "quota-fill" },
                            style: "width: {usage_pct:.1}%;",
                        }
                    }
                    div { class: "small muted",
                        "連線數：{m.connections} / 5 ｜ 串流推播：0 bytes"
                    }
                    if quota_warn {
                        div { class: "small tw-up bold", "⚠ 已達 80% 配額上限，請避免大型歷史回補" }
                    }
                }

                // Incremental Sync Controls + Selective Market Sync Buttons
                div { class: "side-section",
                    div { class: "side-heading",
                        span { "增量同步控制" }
                        span { class: "small muted", "25 req/5s 節流" }
                    }
                    div { class: "chip-row",
                        button {
                            class: "chip",
                            onclick: move |_| {
                                sync_begin.set(days_ago_ymd(90));
                                sync_end.set(today_ymd());
                            },
                            "近 3 月"
                        }
                        button {
                            class: "chip",
                            onclick: move |_| {
                                sync_begin.set(ytd_start_ymd());
                                sync_end.set(today_ymd());
                            },
                            "今年"
                        }
                        button {
                            class: "chip",
                            onclick: move |_| {
                                sync_begin.set(days_ago_ymd(365));
                                sync_end.set(today_ymd());
                            },
                            "近 1 年"
                        }
                    }
                    div { class: "field-group",
                        label { "同步起日" }
                        input {
                            class: "input input-full",
                            r#type: "text",
                            value: "{sync_begin}",
                            oninput: move |e| sync_begin.set(e.value()),
                        }
                    }
                    div { class: "field-group",
                        label { "同步迄日" }
                        input {
                            class: "input input-full",
                            r#type: "text",
                            value: "{sync_end}",
                            oninput: move |e| sync_end.set(e.value()),
                        }
                    }
                    div { class: "chip-row",
                        button {
                            class: if fetch_details() { "chip chip-active" } else { "chip" },
                            onclick: move |_| fetch_details.set(!fetch_details()),
                            if fetch_details() { "✓ 含配對明細" } else { "含配對明細" }
                        }
                        button {
                            class: if force_resync() { "chip chip-active" } else { "chip" },
                            onclick: move |_| force_resync.set(!force_resync()),
                            if force_resync() { "✓ 強制重抓" } else { "增量快取" }
                        }
                    }

                    button {
                        class: "btn btn-primary btn-block",
                        disabled: syncing(),
                        onclick: move |_| {
                            run_full_sync(
                                vec![
                                    "realized".into(),
                                    "positions".into(),
                                    "regulatory".into(),
                                    "index".into(),
                                ],
                                "完整增量同步".into(),
                            );
                        },
                        if syncing() { "同步進行中..." } else { "執行完整增量同步" }
                    }

                    // Selective market sync buttons
                    div { class: "sync-grid",
                        button {
                            class: "btn btn-secondary",
                            disabled: syncing(),
                            onclick: move |_| {
                                run_acct_sync(
                                    vec!["realized".into(), "positions".into()],
                                    "帳務與持股".into(),
                                );
                            },
                            "帳務／持股"
                        }
                        button {
                            class: "btn btn-secondary",
                            disabled: syncing(),
                            onclick: move |_| {
                                run_reg_sync(vec!["regulatory".into()], "處置／注意股".into());
                            },
                            "處置／注意"
                        }
                        button {
                            class: "btn btn-secondary",
                            disabled: syncing(),
                            onclick: move |_| {
                                run_idx_sync(vec!["index".into()], "大盤結構".into());
                            },
                            "大盤結構"
                        }
                        button {
                            class: "btn btn-secondary",
                            disabled: syncing(),
                            onclick: move |_| {
                                run_dq_sync(vec!["daily_quotes".into()], "全市場日行情".into());
                            },
                            "每日行情"
                        }
                    }

                    if syncing() {
                        {
                            let sync_pct = (sync_progress() * 100.0).round();
                            rsx! {
                                div { class: "quota-track",
                                    div {
                                        class: "quota-fill",
                                        style: "width: {sync_pct}%;",
                                    }
                                }
                            }
                        }
                        if let Some(jid) = active_job_id() {
                            button {
                                class: "btn btn-danger-ghost btn-block",
                                onclick: move |_| {
                                    let client = api_cancel.clone();
                                    let id = jid.clone();
                                    spawn(async move {
                                        let _ = client.cancel_sync_job(&id).await;
                                        sync_message.set("已送出中止同步請求".to_string());
                                    });
                                },
                                "中止同步"
                            }
                        }
                    }

                    if !sync_message().is_empty() {
                        div { class: "small muted", "{sync_message}" }
                    }
                }

                // Offline-first local cache stats & clear cache
                div { class: "side-section",
                    div { class: "side-heading",
                        span { "離線優先快取 (SQLite)" }
                        span { class: "small mono", "{fmt_opt_money(m.cache_stats.acc_balance, false)}" }
                    }
                    div { class: "small muted",
                        "已實現 {fmt_int(m.cache_stats.profit_loss_count)} 筆 ｜ 持股 {fmt_int(m.cache_stats.positions_count)} 檔"
                    }
                    div { class: "small muted",
                        "合約 {fmt_int(m.cache_stats.contracts_count)} ｜ 日行情 {fmt_int(m.cache_stats.daily_quotes_count)}"
                    }
                    div { class: "small muted", "{status_msg}" }
                    if !confirm_clear() {
                        button {
                            class: "btn btn-ghost btn-block",
                            onclick: move |_| confirm_clear.set(true),
                            "清除本地快取..."
                        }
                    } else {
                        div { class: "sync-grid",
                            button {
                                class: "btn btn-danger-ghost",
                                onclick: move |_| {
                                    let client = api_clear.clone();
                                    spawn(async move {
                                        confirm_clear.set(false);
                                        match client.clear_cache().await {
                                            Ok(_) => {
                                                sync_message.set("已清除本地快取".to_string());
                                                refresh_nonce += 1;
                                            }
                                            Err(e) => sync_message.set(format!("清除失敗：{e}")),
                                        }
                                    });
                                },
                                "確認清除"
                            }
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| confirm_clear.set(false),
                                "取消"
                            }
                        }
                    }
                }
            }

            // Right Main Workspace
            main { class: "main-area",
                header { class: "top-header",
                    div { class: "header-left",
                        h1 { class: "header-title", "{active_tab().title()}" }
                        div { class: "header-sub", "{active_tab().subtitle()}" }
                    }
                    div { class: "header-right",
                        if !m.market_session.tw.is_empty() {
                            span { class: "pill pill-neutral", "台股：{m.market_session.tw}" }
                        }
                        if !m.market_session.us.is_empty() {
                            span { class: "pill pill-neutral", "美股：{m.market_session.us}" }
                        }
                        if let Some(ref h) = h_opt {
                            span { class: "pill pill-brand mono",
                                "DuckDB {h.duckdb_version} • Shioaji {h.shioaji_version}"
                            }
                        } else {
                            span { class: "pill pill-neutral mono", "{api.base_url()}" }
                        }
                        button {
                            class: "btn btn-secondary",
                            onclick: move |_| refresh_nonce += 1,
                            "重新整理"
                        }
                    }
                }

                section { class: "content-body",
                    match active_tab() {
                        AppTab::Overview => rsx! { OverviewView { api: api.clone(), refresh_nonce } },
                        AppTab::Realized => rsx! { RealizedView { api: api.clone(), refresh_nonce } },
                        AppTab::Positions => rsx! { PositionsView { api: api.clone(), refresh_nonce } },
                        AppTab::MarketWatchlist => rsx! { MarketView { api: api.clone(), refresh_nonce } },
                        AppTab::StockKbar => rsx! { StockKbarView { api: api.clone() } },
                        AppTab::RiskChips => rsx! { RiskChipsView { api: api.clone(), refresh_nonce } },
                        AppTab::LiveStream => rsx! { LiveStreamView { api: api.clone() } },
                        AppTab::SqlStudio => rsx! { SqlStudioView { api: api.clone() } },
                    }
                }
            }
        }
    }
}
