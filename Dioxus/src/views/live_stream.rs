//! Tab 7: 即時串流 (Zero-Quota SSE Live Quote / Tick / BidAsk / Odd-Lot / KBar / Index / Scanner Feed).

use crate::api::{ApiClient, StreamSubscriptionRequest, StreamTarget};
use crate::views::MessageBanner;
use chrono::Local;
use dioxus::prelude::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Debug)]
struct LiveFeedItem {
    id: u64,
    received_at: String,
    event_type: String,
    summary: String,
    raw_json: String,
}

#[component]
pub fn LiveStreamView(api: ApiClient) -> Element {
    let mut ticks_input = use_signal(|| "2330,2317".to_string());
    let mut bidasks_input = use_signal(|| "2330".to_string());
    let mut odd_lots_input = use_signal(String::new);
    let mut kbars_input = use_signal(String::new);
    let mut index_streams = use_signal(|| true);
    let mut scanner_signals = use_signal(|| vec!["volume_burst".to_string(), "trade_surge".to_string()]);

    let mut connected = use_signal(|| false);
    let mut stop_flag = use_signal(|| Arc::new(AtomicBool::new(false)));
    let mut feed = use_signal(Vec::<LiveFeedItem>::new);
    let mut event_seq = use_signal(|| 0u64);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);

    let parse_codes = |raw: &str| -> Vec<String> {
        raw.split([',', ' ', '、'])
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
            .collect()
    };

    let estimated_topics = parse_codes(&ticks_input()).len()
        + parse_codes(&bidasks_input()).len()
        + parse_codes(&odd_lots_input()).len()
        + parse_codes(&kbars_input()).len()
        + if index_streams() { 4 } else { 0 }
        + scanner_signals().len();

    let api_sub = api.clone();
    let api_unsub = api.clone();

    rsx! {
        div { class: "view-stack",
            div { class: "card",
                div { class: "card-head",
                    h3 { "零流量即時串流訂閱控制（SSE / Shioaji 推播 0 bytes）" }
                    div { class: "chip-row",
                        span {
                            class: if estimated_topics > 180 { "pill pill-up" } else { "pill pill-brand" },
                            "預計訂閱數：{estimated_topics} / 200"
                        }
                        if connected() {
                            span { class: "pill pill-brand", "● SSE 串流連線中" }
                        } else {
                            span { class: "pill pill-neutral", "○ 未連線" }
                        }
                    }
                }

                div { class: "stream-form-grid",
                    div { class: "field-group",
                        label { "逐筆成交 Tick 代碼（逗號分隔）" }
                        input {
                            class: "input",
                            r#type: "text",
                            placeholder: "2330,2317,AAPL",
                            value: "{ticks_input}",
                            oninput: move |e| ticks_input.set(e.value()),
                        }
                    }
                    div { class: "field-group",
                        label { "五檔委買賣 BidAsk 代碼" }
                        input {
                            class: "input",
                            r#type: "text",
                            placeholder: "2330",
                            value: "{bidasks_input}",
                            oninput: move |e| bidasks_input.set(e.value()),
                        }
                    }
                    div { class: "field-group",
                        label { "盤中零股 Odd-Lot 代碼" }
                        input {
                            class: "input",
                            r#type: "text",
                            placeholder: "0050,2330",
                            value: "{odd_lots_input}",
                            oninput: move |e| odd_lots_input.set(e.value()),
                        }
                    }
                    div { class: "field-group",
                        label { "即時 1 分 KBar 代碼" }
                        input {
                            class: "input",
                            r#type: "text",
                            placeholder: "2330",
                            value: "{kbars_input}",
                            oninput: move |e| kbars_input.set(e.value()),
                        }
                    }
                }

                div { class: "toolbar-inline",
                    div { class: "chip-row",
                        button {
                            class: if index_streams() { "chip chip-active" } else { "chip" },
                            onclick: move |_| index_streams.set(!index_streams()),
                            if index_streams() { "✓ 自算指數＋產業點數貢獻" } else { "自算指數＋產業點數貢獻" }
                        }
                        for (sig_id, lbl) in [
                            ("volume_burst", "單筆爆量"),
                            ("trade_surge", "急拉 >1%"),
                            ("trade_drop", "急殺 >1%"),
                            ("bid_touch_limit_up", "觸及漲停"),
                            ("ask_touch_limit_down", "觸及跌停"),
                        ] {
                            {
                                let active = scanner_signals().iter().any(|s| s == sig_id);
                                rsx! {
                                    button {
                                        key: "sig-{sig_id}",
                                        class: if active { "chip chip-active" } else { "chip" },
                                        onclick: move |_| {
                                            let mut cur = scanner_signals();
                                            if let Some(pos) = cur.iter().position(|s| s == sig_id) {
                                                cur.remove(pos);
                                            } else {
                                                cur.push(sig_id.to_string());
                                            }
                                            scanner_signals.set(cur);
                                        },
                                        "{lbl}"
                                    }
                                }
                            }
                        }
                    }

                    div { class: "chip-row",
                        button {
                            class: "btn btn-primary",
                            disabled: estimated_topics > 200,
                            onclick: move |_| {
                                // Stop existing stream if any
                                stop_flag().store(true, Ordering::SeqCst);
                                let new_flag = Arc::new(AtomicBool::new(false));
                                stop_flag.set(new_flag.clone());

                                let req = StreamSubscriptionRequest {
                                    ticks: parse_codes(&ticks_input())
                                        .iter()
                                        .map(|c| StreamTarget::from_code(c))
                                        .collect(),
                                    bidasks: parse_codes(&bidasks_input())
                                        .iter()
                                        .map(|c| StreamTarget::from_code(c))
                                        .collect(),
                                    odd_lots: parse_codes(&odd_lots_input())
                                        .iter()
                                        .map(|c| StreamTarget::from_code(c))
                                        .collect(),
                                    kbars: parse_codes(&kbars_input())
                                        .iter()
                                        .map(|c| StreamTarget::from_code(c))
                                        .collect(),
                                    index_streams: index_streams(),
                                    index_codes: vec!["IX0001".to_string()],
                                    scanner_signals: scanner_signals(),
                                    scanner_exchanges: vec!["TSE".to_string(), "OTC".to_string()],
                                };
                                let client = api_sub.clone();
                                spawn(async move {
                                    error.set(None);
                                    notice.set(None);
                                    match client.update_stream_subscriptions(&req).await {
                                        Ok(resp) => {
                                            if let Some(warn) = resp.get("warning").and_then(|v| v.as_str()) {
                                                notice.set(Some(warn.to_string()));
                                            } else {
                                                notice.set(Some("已套用訂閱並建立零流量 SSE 串流".to_string()));
                                            }
                                        }
                                        Err(e) => {
                                            error.set(Some(e));
                                            return;
                                        }
                                    }
                                    connected.set(true);
                                    let res = client
                                        .stream_market_events(|frame| {
                                            if new_flag.load(Ordering::SeqCst) {
                                                return false;
                                            }
                                            let next_id = event_seq() + 1;
                                            event_seq.set(next_id);
                                            let summary = summarize_event(&frame.event, &frame.data);
                                            let item = LiveFeedItem {
                                                id: next_id,
                                                received_at: Local::now().format("%H:%M:%S").to_string(),
                                                event_type: frame.event,
                                                summary,
                                                raw_json: frame.data,
                                            };
                                            let mut list = feed.write();
                                            list.insert(0, item);
                                            if list.len() > 200 {
                                                list.truncate(200);
                                            }
                                            true
                                        })
                                        .await;
                                    connected.set(false);
                                    if let Err(e) = res {
                                        if !new_flag.load(Ordering::SeqCst) {
                                            error.set(Some(e));
                                        }
                                    }
                                });
                            },
                            if connected() { "更新訂閱並重連" } else { "訂閱並開始接收 SSE" }
                        }
                        button {
                            class: "btn btn-danger-ghost",
                            disabled: !connected(),
                            onclick: move |_| {
                                stop_flag().store(true, Ordering::SeqCst);
                                connected.set(false);
                                let client = api_unsub.clone();
                                spawn(async move {
                                    let _ = client.clear_stream_subscriptions().await;
                                    notice.set(Some("已取消訂閱並釋放 Shioaji 串流額度".to_string()));
                                });
                            },
                            "取消訂閱並斷線"
                        }
                        button {
                            class: "btn btn-ghost",
                            onclick: move |_| feed.set(Vec::new()),
                            "清空訊息"
                        }
                    }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            // Live SSE event feed table
            div { class: "card",
                div { class: "card-head",
                    h3 { "即時行情與異動訊號流（保留最新 200 筆）" }
                    span { class: "muted", "事件類型：tick / bidask / odd_tick / kbar_1m / us_tick / calc_index / scanner_signal" }
                }
                div { class: "table-wrap",
                    table { class: "data-table",
                        thead {
                            tr {
                                th { "時間" }
                                th { "事件類型" }
                                th { "重點摘要" }
                                th { "原始酬載 (JSON)" }
                            }
                        }
                        tbody {
                            if feed().is_empty() {
                                tr {
                                    td { colspan: "4", class: "empty-cell", "尚未收到即時事件（請於交易時段點擊「訂閱並開始接收 SSE」）" }
                                }
                            } else {
                                for ev in feed() {
                                    tr { key: "ev-{ev.id}",
                                        td { class: "mono muted", "{ev.received_at}" }
                                        td { span { class: "pill pill-brand", "{ev.event_type}" } }
                                        td { class: "mono bold", "{ev.summary}" }
                                        td { class: "mono muted wrap-cell", "{ev.raw_json}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn summarize_event(event: &str, data: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
        let code = v
            .get("code")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let close = v
            .get("close")
            .or_else(|| v.get("price"))
            .and_then(|x| x.as_f64());
        let vol = v.get("volume").and_then(|x| x.as_i64());
        let scanner = v.get("scanner_id").and_then(|x| x.as_str()).unwrap_or("");
        let mut parts = Vec::new();
        if !code.is_empty() {
            parts.push(code.to_string());
        }
        if let Some(p) = close {
            parts.push(format!("價 {p:.2}"));
        }
        if let Some(q) = vol {
            parts.push(format!("量 {q}"));
        }
        if !scanner.is_empty() {
            parts.push(format!("訊號 {scanner}"));
        }
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    format!("[{event}]")
}
