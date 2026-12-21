//! Tab 6: 籌碼與風控 (Credit Enquiries, Short Stock Sources, Punish Stocks, Notice Stocks,
//! Portfolio Risk Radar, and Index Components + 32 Industry Weights SVG Chart).

use crate::api::{
    ApiClient, CreditEnquireItem, IndexComponentsResponse, NoticeItem, PunishItem, RiskRadarItem,
    ShortStockSourceItem,
};
use crate::charts::IndustryWeightBarChart;
use crate::format::{fmt_int, fmt_opt_price, fmt_pct, fmt_price, fmt_yi, pnl_class};
use crate::views::MessageBanner;
use dioxus::prelude::*;

#[component]
pub fn RiskChipsView(api: ApiClient, refresh_nonce: Signal<u64>) -> Element {
    let mut sub_tab = use_signal(|| "radar".to_string()); // "radar" | "punish" | "notice" | "credit" | "index"
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);

    let mut radar_rows = use_signal(Vec::<RiskRadarItem>::new);
    let mut punish_rows = use_signal(Vec::<PunishItem>::new);
    let mut notice_rows = use_signal(Vec::<NoticeItem>::new);

    let mut credit_codes_input = use_signal(|| "2330,2317,2454,0050".to_string());
    let mut credit_rows = use_signal(Vec::<CreditEnquireItem>::new);
    let mut short_rows = use_signal(Vec::<ShortStockSourceItem>::new);

    let mut index_code = use_signal(|| "IX0001".to_string());
    let mut index_data = use_signal(IndexComponentsResponse::default);
    let mut trigger_reload = use_signal(|| 0u64);

    let api_init = api.clone();
    use_effect(move || {
        let _sync_tick = refresh_nonce();
        let _r = trigger_reload();
        let idx = index_code();
        let client = api_init.clone();
        spawn(async move {
            loading.set(true);
            error.set(None);
            let (r_res, p_res, n_res, i_res) = tokio::join!(
                client.risk_radar(),
                client.risk_punish(false),
                client.risk_notice(false),
                client.index_components(&idx, false),
            );
            if let Ok(v) = r_res {
                radar_rows.set(v);
            }
            if let Ok(v) = p_res {
                punish_rows.set(v);
            }
            if let Ok(v) = n_res {
                notice_rows.set(v);
            }
            if let Ok(v) = i_res {
                index_data.set(v);
            }
            loading.set(false);
        });
    });

    let api_ref_punish = api.clone();
    let api_ref_notice = api.clone();
    let api_ref_credit = api.clone();
    let api_ref_index = api.clone();

    let idx_resp = index_data();

    rsx! {
        div { class: "view-stack",
            div { class: "card toolbar",
                div { class: "chip-row",
                    for (key, lbl) in [
                        ("radar", "持股／自選風險雷達"),
                        ("punish", "全市場處置股"),
                        ("notice", "全市場注意股"),
                        ("credit", "資券餘額與或有券源"),
                        ("index", "大盤成分股與 32 產業權重"),
                    ] {
                        button {
                            class: if sub_tab() == key { "chip chip-active" } else { "chip" },
                            onclick: move |_| sub_tab.set(key.to_string()),
                            "{lbl}"
                        }
                    }
                }
                button {
                    class: "btn btn-ghost",
                    disabled: loading(),
                    onclick: move |_| trigger_reload += 1,
                    if loading() { "讀取中..." } else { "重新讀取快取" }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            if sub_tab() == "radar" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "持股＋自選股監理與籌碼風險雷達（v_portfolio_risk_radar）" }
                        span { class: "muted", "共追蹤 {radar_rows().len()} 檔" }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "代碼" }
                                    th { "名稱" }
                                    th { "追蹤來源" }
                                    th { "處置狀態" }
                                    th { "處置迄日" }
                                    th { "注意狀態" }
                                    th { class: "num", "融資剩餘張" }
                                    th { class: "num", "融券剩餘張" }
                                    th { class: "num", "或有券源" }
                                }
                            }
                            tbody {
                                if radar_rows().is_empty() {
                                    tr {
                                        td { colspan: "9", class: "empty-cell", "尚無風險雷達資料（請先同步持股、處置/注意股與資券）" }
                                    }
                                } else {
                                    for r in radar_rows() {
                                        tr { key: "rr-{r.code}",
                                            td { class: "mono bold", "{r.code}" }
                                            td { "{r.name}" }
                                            td { span { class: "pill pill-neutral", "{r.sources}" } }
                                            td {
                                                if !r.punish.is_empty() {
                                                    span { class: "pill pill-up", "{r.punish}" }
                                                } else {
                                                    span { class: "muted", "正常" }
                                                }
                                            }
                                            td { class: "mono", "{r.punish_end_date}" }
                                            td {
                                                if !r.notice.is_empty() {
                                                    span { class: "pill pill-warn", "{r.notice}" }
                                                } else {
                                                    span { class: "muted", "正常" }
                                                }
                                            }
                                            td { class: "num mono", {r.margin_unit.map(fmt_int).unwrap_or_else(|| "—".to_string())} }
                                            td { class: "num mono", {r.short_unit.map(fmt_int).unwrap_or_else(|| "—".to_string())} }
                                            td { class: "num mono", {r.short_stock_source.map(fmt_int).unwrap_or_else(|| "—".to_string())} }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if sub_tab() == "punish" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "全市場現行處置股（共 {punish_rows().len()} 檔）" }
                        button {
                            class: "btn btn-secondary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_ref_punish.clone();
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    match client.risk_punish(true).await {
                                        Ok(rows) => {
                                            notice.set(Some(format!("已更新處置股共 {} 檔", rows.len())));
                                            punish_rows.set(rows);
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            "線上更新處置股"
                        }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "代碼" }
                                    th { "名稱 / 標記" }
                                    th { "處置起訖" }
                                    th { "撮合間隔" }
                                    th { class: "num", "單筆 / 單日上限" }
                                    th { "處置說明" }
                                }
                            }
                            tbody {
                                if punish_rows().is_empty() {
                                    tr {
                                        td { colspan: "6", class: "empty-cell", "尚無處置股資料" }
                                    }
                                } else {
                                    for p in punish_rows() {
                                        tr { key: "pu-{p.code}-{p.start_date}",
                                            td { class: "mono bold", "{p.code}" }
                                            td {
                                                span { "{p.name} " }
                                                if p.is_held {
                                                    span { class: "pill pill-up", "持股" }
                                                }
                                                if p.is_watched {
                                                    span { class: "pill pill-warn", "自選" }
                                                }
                                            }
                                            td { class: "mono", "{p.start_date} ~ {p.end_date}" }
                                            td { span { class: "pill pill-up", "{p.interval}" } }
                                            td { class: "num mono", "{fmt_opt_price(p.unit_limit)} / {fmt_opt_price(p.total_limit)}" }
                                            td { class: "wrap-cell", "{p.description}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if sub_tab() == "notice" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "全市場注意股（共 {notice_rows().len()} 檔）" }
                        button {
                            class: "btn btn-secondary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_ref_notice.clone();
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    match client.risk_notice(true).await {
                                        Ok(rows) => {
                                            notice.set(Some(format!("已更新注意股共 {} 檔", rows.len())));
                                            notice_rows.set(rows);
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            "線上更新注意股"
                        }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "公告日" }
                                    th { "代碼" }
                                    th { "名稱 / 標記" }
                                    th { class: "num", "收盤價" }
                                    th { "注意原因" }
                                }
                            }
                            tbody {
                                if notice_rows().is_empty() {
                                    tr {
                                        td { colspan: "5", class: "empty-cell", "尚無注意股資料" }
                                    }
                                } else {
                                    for n in notice_rows() {
                                        tr { key: "no-{n.code}-{n.announced_date}",
                                            td { class: "mono", "{n.announced_date}" }
                                            td { class: "mono bold", "{n.code}" }
                                            td {
                                                span { "{n.name} " }
                                                if n.is_held {
                                                    span { class: "pill pill-up", "持股" }
                                                }
                                                if n.is_watched {
                                                    span { class: "pill pill-warn", "自選" }
                                                }
                                            }
                                            td { class: "num mono", "{fmt_opt_price(n.close)}" }
                                            td { class: "wrap-cell", "{n.reason}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if sub_tab() == "credit" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "批次查詢資券餘額 (credit_enquires) 與或有券源 (short_stock_sources)" }
                        span { class: "muted", "以逗號分隔台股代碼" }
                    }
                    div { class: "toolbar-inline",
                        input {
                            class: "input input-wide",
                            r#type: "text",
                            value: "{credit_codes_input}",
                            oninput: move |e| credit_codes_input.set(e.value()),
                        }
                        button {
                            class: "btn btn-primary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_ref_credit.clone();
                                let codes: Vec<String> = credit_codes_input()
                                    .split([',', ' ', '、'])
                                    .map(|s| s.trim().to_uppercase())
                                    .filter(|s| !s.is_empty())
                                    .collect();
                                if codes.is_empty() {
                                    return;
                                }
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    match client.refresh_credit(&codes).await {
                                        Ok(resp) => {
                                            notice.set(Some(format!(
                                                "已更新 {} 檔資券與 {} 檔券源",
                                                resp.credit_enquires.len(),
                                                resp.short_stock_sources.len()
                                            )));
                                            credit_rows.set(resp.credit_enquires);
                                            short_rows.set(resp.short_stock_sources);
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            if loading() { "查詢中..." } else { "批次查詢資券與券源" }
                        }
                    }

                    div { class: "split-2",
                        div {
                            h4 { class: "sub-heading", "資券餘額明細" }
                            table { class: "data-table",
                                thead {
                                    tr {
                                        th { "代碼" }
                                        th { class: "num", "融資剩餘張" }
                                        th { class: "num", "融券剩餘張" }
                                        th { class: "num", "融資成數" }
                                        th { class: "num", "融券保證金" }
                                        th { "更新時間" }
                                    }
                                }
                                tbody {
                                    if credit_rows().is_empty() {
                                        tr { td { colspan: "6", class: "empty-cell", "尚未查詢" } }
                                    } else {
                                        for c in credit_rows() {
                                            tr { key: "ce-{c.code}",
                                                td { class: "mono bold", "{c.code}" }
                                                td { class: "num mono", "{fmt_int(c.margin_unit)}" }
                                                td { class: "num mono", "{fmt_int(c.short_unit)}" }
                                                td { class: "num mono", "{c.margin_loan_ratio}%" }
                                                td { class: "num mono", "{c.short_margin_ratio}%" }
                                                td { class: "mono muted", "{c.update_time}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div {
                            h4 { class: "sub-heading", "或有券源 (ShortStockSource)" }
                            table { class: "data-table",
                                thead {
                                    tr {
                                        th { "代碼" }
                                        th { class: "num", "可借/或有券源張數" }
                                    }
                                }
                                tbody {
                                    if short_rows().is_empty() {
                                        tr { td { colspan: "2", class: "empty-cell", "尚未查詢" } }
                                    } else {
                                        for s in short_rows() {
                                            tr { key: "ss-{s.code}",
                                                td { class: "mono bold", "{s.code}" }
                                                td { class: "num mono bold", "{fmt_int(s.short_stock_source)}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if sub_tab() == "index" {
                div { class: "card",
                    div { class: "card-head",
                        div { class: "chip-row",
                            for (code, lbl) in [("IX0001", "IX0001 加權指數"), ("IX0043", "IX0043 櫃買指數")] {
                                button {
                                    class: if index_code() == code { "chip chip-active" } else { "chip" },
                                    onclick: move |_| {
                                        index_code.set(code.to_string());
                                        trigger_reload += 1;
                                    },
                                    "{lbl}"
                                }
                            }
                        }
                        button {
                            class: "btn btn-secondary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_ref_index.clone();
                                let idx = index_code();
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    match client.index_components(&idx, true).await {
                                        Ok(resp) => {
                                            notice.set(Some(format!(
                                                "已即時更新 {idx}：{} 個產業、{} 檔成分股",
                                                resp.industries.len(),
                                                resp.components.len()
                                            )));
                                            index_data.set(resp);
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            "線上更新大盤結構"
                        }
                    }

                    // Pure inline SVG horizontal bar chart of industry weights & performance
                    IndustryWeightBarChart {
                        index_code: index_code(),
                        groups: idx_resp.industries.clone(),
                    }

                    // Top index point contributors table
                    h4 { class: "sub-heading", "權值點數貢獻排行（前 25 檔）" }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "代碼" }
                                    th { "名稱" }
                                    th { "產業" }
                                    th { class: "num", "現價" }
                                    th { class: "num", "漲跌幅" }
                                    th { class: "num", "貢獻點數" }
                                    th { class: "num", "權重%" }
                                    th { class: "num", "成交金額" }
                                }
                            }
                            tbody {
                                {
                                    let contrib = if !idx_resp.top_contributors.is_empty() {
                                        idx_resp.top_contributors.clone()
                                    } else {
                                        idx_resp.components.iter().take(25).cloned().collect()
                                    };
                                    if contrib.is_empty() {
                                        rsx! {
                                            tr { td { colspan: "8", class: "empty-cell", "尚無成分股貢獻資料" } }
                                        }
                                    } else {
                                        rsx! {
                                            for c in contrib.into_iter().take(25) {
                                                tr { key: "ic-{c.code}",
                                                    td { class: "mono bold", "{c.code}" }
                                                    td { "{c.name}" }
                                                    td { class: "muted", "{c.category}" }
                                                    td { class: "num mono", "{fmt_price(c.price)}" }
                                                    td { class: "num mono {pnl_class(c.pct_chg)}", "{fmt_pct(c.pct_chg, true)}" }
                                                    td { class: "num mono bold {pnl_class(c.points)}", "{c.points:+.2}" }
                                                    td { class: "num mono", "{c.reference_weight_ppm as f64 / 10_000.0:.2}%" }
                                                    td { class: "num mono", "{fmt_yi(c.total_amount)}" }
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
}
