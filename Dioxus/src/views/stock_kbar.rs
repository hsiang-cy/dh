//! Tab 5: 個股行情與 K 線 (Contract Search TW/US/NDX, Snapshot & Spec Card,
//! SVG K-Bar Candlestick + Volume Chart, Historical Ticks Table).

use crate::api::{
    ApiClient, ContractCatalogItem, ContractInfoResponse, KbarPoint, TickItem,
};
use crate::charts::KbarCandlestickChart;
use crate::format::{
    days_ago_ymd, fmt_int, fmt_opt_pct, fmt_opt_price, fmt_price, pnl_class, today_ymd,
};
use crate::views::MessageBanner;
use dioxus::prelude::*;

#[component]
pub fn StockKbarView(api: ApiClient) -> Element {
    let mut search_q = use_signal(String::new);
    let mut search_region = use_signal(|| "ALL".to_string());
    let mut search_results = use_signal(Vec::<ContractCatalogItem>::new);

    let mut region = use_signal(|| "TW".to_string());
    let mut code = use_signal(|| "2330".to_string());
    let mut interval = use_signal(|| "15m".to_string());
    let mut start_date = use_signal(|| days_ago_ymd(14));
    let mut end_date = use_signal(today_ymd);
    let mut tick_date = use_signal(today_ymd);

    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);
    let mut info = use_signal(|| None::<ContractInfoResponse>);
    let mut kbars = use_signal(Vec::<KbarPoint>::new);
    let mut ticks = use_signal(Vec::<TickItem>::new);

    let api_search = api.clone();
    let api_load = api.clone();
    let api_ticks = api.clone();

    rsx! {
        div { class: "view-stack",
            // Contract search bar (TW / US / NDX)
            div { class: "card",
                div { class: "card-head",
                    h3 { "跨市場合約搜尋（台股 / 美股 / 指數 IX0001・NDX）" }
                    div { class: "chip-row",
                        for (r, c, lbl) in [
                            ("TW", "2330", "2330 台積電"),
                            ("TW", "IX0001", "IX0001 加權"),
                            ("US", "AAPL", "AAPL 美股"),
                            ("US", "NVDA", "NVDA 美股"),
                            ("US", "NDX", "NDX 那斯達克"),
                        ] {
                            button {
                                class: "chip",
                                onclick: move |_| {
                                    region.set(r.to_string());
                                    code.set(c.to_string());
                                },
                                "{lbl}"
                            }
                        }
                    }
                }
                div { class: "toolbar-inline",
                    div { class: "chip-row",
                        for r in ["ALL", "TW", "US"] {
                            button {
                                class: if search_region() == r { "chip chip-active" } else { "chip" },
                                onclick: move |_| search_region.set(r.to_string()),
                                "{r}"
                            }
                        }
                    }
                    input {
                        class: "input",
                        r#type: "text",
                        placeholder: "搜尋代碼或名稱（如 2330、台積、AAPL、NDX）",
                        value: "{search_q}",
                        oninput: move |e| search_q.set(e.value()),
                    }
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| {
                            let client = api_search.clone();
                            let q = search_q();
                            let r = search_region();
                            spawn(async move {
                                error.set(None);
                                match client.search_contracts(&q, &r, 25).await {
                                    Ok(list) => search_results.set(list),
                                    Err(e) => error.set(Some(e)),
                                }
                            });
                        },
                        "搜尋商品檔"
                    }
                }

                if !search_results().is_empty() {
                    div { class: "search-results",
                        for c in search_results() {
                            {
                                let cr = c.region.clone();
                                let cc = c.code.clone();
                                rsx! {
                                    button {
                                        key: "sr-{c.region}-{c.security_type}-{c.code}",
                                        class: "search-pill",
                                        onclick: move |_| {
                                            region.set(cr.clone());
                                            code.set(cc.clone());
                                            search_results.set(Vec::new());
                                        },
                                        span { class: "pill pill-neutral", "{c.region}/{c.security_type}" }
                                        strong { class: "mono", " {c.code} " }
                                        span { "{c.name}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // K-bar query controls
            div { class: "card toolbar",
                div { class: "chip-row",
                    for r in ["TW", "US"] {
                        button {
                            class: if region() == r { "chip chip-active" } else { "chip" },
                            onclick: move |_| region.set(r.to_string()),
                            "{r}"
                        }
                    }
                }
                div { class: "field-group",
                    label { "代碼" }
                    input {
                        class: "input input-sm",
                        r#type: "text",
                        value: "{code}",
                        oninput: move |e| code.set(e.value().to_uppercase()),
                    }
                }
                div { class: "field-group",
                    label { "起日" }
                    input {
                        class: "input",
                        r#type: "text",
                        value: "{start_date}",
                        oninput: move |e| start_date.set(e.value()),
                    }
                }
                div { class: "field-group",
                    label { "迄日" }
                    input {
                        class: "input",
                        r#type: "text",
                        value: "{end_date}",
                        oninput: move |e| end_date.set(e.value()),
                    }
                }
                div { class: "chip-row",
                    for iv in ["1m", "5m", "15m", "60m", "1d"] {
                        button {
                            class: if interval() == iv { "chip chip-active" } else { "chip" },
                            onclick: move |_| interval.set(iv.to_string()),
                            "{iv}"
                        }
                    }
                }
                button {
                    class: "btn btn-primary",
                    disabled: loading(),
                    onclick: move |_| {
                        let client = api_load.clone();
                        let r = region();
                        let c = code().trim().to_uppercase();
                        let s = start_date();
                        let e_dt = end_date();
                        let iv = interval();
                        spawn(async move {
                            loading.set(true);
                            error.set(None);
                            notice.set(None);
                            let (info_res, kb_res) = tokio::join!(
                                client.contract_info(&r, &c),
                                client.kbars(&r, &c, &s, &e_dt, &iv),
                            );
                            if let Ok(ci) = info_res {
                                info.set(Some(ci));
                            }
                            match kb_res {
                                Ok(bars) => {
                                    notice.set(Some(format!("已載入 {r}/{c} {iv} K 線共 {} 根", bars.len())));
                                    kbars.set(bars);
                                }
                                Err(e) => error.set(Some(e)),
                            }
                            loading.set(false);
                        });
                    },
                    if loading() { "查詢中..." } else { "載入個股與 K 線" }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            // Snapshot & Contract Specification Card
            if let Some(ci) = info() {
                div { class: "split-2",
                    div { class: "card",
                        div { class: "card-head",
                            h3 { "{ci.code} {ci.name} ({ci.region}/{ci.exchange})" }
                            div { class: "chip-row",
                                if ci.disposition_level > 0 {
                                    span { class: "pill pill-up", "處置 Lv.{ci.disposition_level}" }
                                }
                                if ci.attention_flag > 0 {
                                    span { class: "pill pill-warn", "注意股" }
                                }
                                if !ci.day_trade.is_empty() {
                                    span { class: "pill pill-brand", "當沖：{ci.day_trade}" }
                                }
                            }
                        }
                        if let Some(ref snap) = ci.snapshot {
                            {
                                let chg = snap.change_price.unwrap_or(0.0);
                                rsx! {
                                    div { class: "snap-hero",
                                        div { class: "snap-price mono {pnl_class(chg)}", "{fmt_opt_price(snap.close)}" }
                                        div { class: "snap-delta mono {pnl_class(chg)}",
                                            "{fmt_opt_price(snap.change_price)} ({fmt_opt_pct(snap.change_rate, true)})"
                                        }
                                        div { class: "muted",
                                            "開 {fmt_opt_price(snap.open)} ｜ 高 {fmt_opt_price(snap.high)} ｜ 低 {fmt_opt_price(snap.low)} ｜ 總量 "
                                            {snap.total_volume.map(fmt_int).unwrap_or_else(|| "—".to_string())}
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "muted", "參考價：{fmt_opt_price(ci.reference)}（尚未載入最新快照）" }
                        }
                    }

                    div { class: "card",
                        div { class: "card-head",
                            h3 { "商品規格與資券籌碼" }
                            span { class: "muted", "{ci.currency} ｜ {ci.category}" }
                        }
                        div { class: "spec-grid",
                            div { class: "spec-item",
                                span { class: "muted", "漲停 / 跌停" }
                                span { class: "mono",
                                    span { class: "tw-up", "{fmt_opt_price(ci.limit_up)}" }
                                    " / "
                                    span { class: "tw-down", "{fmt_opt_price(ci.limit_down)}" }
                                }
                            }
                            div { class: "spec-item",
                                span { class: "muted", "融資成數 / 剩餘張" }
                                span { class: "mono",
                                    {ci.display_margin_loan_pct().map(|v| format!("{v:.0}%")).unwrap_or_else(|| "—".to_string())}
                                    " / "
                                    {ci.display_margin_unit().map(fmt_int).unwrap_or_else(|| "—".to_string())}
                                }
                            }
                            div { class: "spec-item",
                                span { class: "muted", "融券保證金 / 剩餘張" }
                                span { class: "mono",
                                    {ci.display_short_margin_pct().map(|v| format!("{v:.0}%")).unwrap_or_else(|| "—".to_string())}
                                    " / "
                                    {ci.display_short_unit().map(fmt_int).unwrap_or_else(|| "—".to_string())}
                                }
                            }
                            div { class: "spec-item",
                                span { class: "muted", "或有券源" }
                                span { class: "mono",
                                    {ci.short_stock_source.map(fmt_int).unwrap_or_else(|| "—".to_string())}
                                }
                            }
                            if !ci.industry_l1.is_empty() || !ci.fund_sponsor.is_empty() {
                                div { class: "spec-item",
                                    span { class: "muted", "美股 RBICS / ETF" }
                                    span { "{ci.industry_l1} {ci.industry_l2} {ci.fund_sponsor}" }
                                }
                                div { class: "spec-item",
                                    span { class: "muted", "費用率 / 配息頻率" }
                                    span { class: "mono",
                                        "{fmt_opt_pct(ci.expense_ratio, false)} / {ci.dividend_frequency}"
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // SVG K-bar candlestick + volume chart
            div { class: "card",
                div { class: "card-head",
                    h3 { "K 線與成交量（SVG 原生向量繪圖）" }
                    span { class: "muted", "SQLite 優先快取 + DuckDB time_bucket 重採樣" }
                }
                KbarCandlestickChart {
                    code: code(),
                    interval: interval(),
                    bars: kbars(),
                }
            }

            // Historical Ticks viewer (respecting 10/day intraday quota!)
            div { class: "card",
                div { class: "card-head",
                    h3 { "歷史逐筆成交 Ticks（盤中控管每日 ≤ 10 次額度）" }
                    div { class: "inline-form",
                        input {
                            class: "input",
                            r#type: "text",
                            placeholder: "YYYY-MM-DD",
                            value: "{tick_date}",
                            oninput: move |e| tick_date.set(e.value()),
                        }
                        button {
                            class: "btn btn-secondary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_ticks.clone();
                                let r = region();
                                let c = code().trim().to_uppercase();
                                let d = tick_date();
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    match client.ticks(&r, &c, &d).await {
                                        Ok(list) => {
                                            notice.set(Some(format!("已載入 {r}/{c} ({d}) 逐筆成交共 {} 筆（顯示前 200 筆）", list.len())));
                                            ticks.set(list.into_iter().take(200).collect());
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            "查詢單日 Ticks"
                        }
                    }
                }
                div { class: "table-wrap",
                    table { class: "data-table",
                        thead {
                            tr {
                                th { "時間" }
                                th { class: "num", "成交價" }
                                th { class: "num", "成交量" }
                                th { class: "num", "委買價" }
                                th { class: "num", "委買量" }
                                th { class: "num", "委賣價" }
                                th { class: "num", "委賣量" }
                                th { "內外盤" }
                            }
                        }
                        tbody {
                            if ticks().is_empty() {
                                tr {
                                    td { colspan: "8", class: "empty-cell", "尚未載入逐筆成交（建議盤後查詢以節省盤中 10 次額度）" }
                                }
                            } else {
                                for (idx, t) in ticks().into_iter().enumerate() {
                                    {
                                        let (side_lbl, side_cls) = match t.tick_type {
                                            1 => ("外盤", "pill pill-up"),
                                            2 => ("內盤", "pill pill-down"),
                                            _ => ("中立", "pill pill-neutral"),
                                        };
                                        rsx! {
                                            tr { key: "tk-{idx}-{t.ts}",
                                                td { class: "mono", "{t.display_time()}" }
                                                td { class: "num mono bold", "{fmt_price(t.close)}" }
                                                td { class: "num mono", "{fmt_int(t.volume)}" }
                                                td { class: "num mono", "{fmt_price(t.bid_price)}" }
                                                td { class: "num mono muted", "{fmt_int(t.bid_volume)}" }
                                                td { class: "num mono", "{fmt_price(t.ask_price)}" }
                                                td { class: "num mono muted", "{fmt_int(t.ask_volume)}" }
                                                td { span { class: "{side_cls}", "{side_lbl}" } }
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
    }
}
