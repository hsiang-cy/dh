//! Tab 2: 已實現損益 (Realized P&L) — filters, summary cards, official summary reconciliation,
//! paginated list, expandable buy-side details, and UTF-8-SIG CSV export.

use crate::api::{
    ApiClient, RealizedDetailItem, RealizedItem, RealizedSummaryResponse, TradeFilter,
};
use crate::format::{
    export_csv_file, fmt_int, fmt_money, fmt_pct, fmt_price, pnl_class, pnl_pill_class,
};
use crate::views::{KpiCard, MessageBanner};
use dioxus::prelude::*;
use std::collections::HashMap;

const PAGE_SIZE: u32 = 25;

#[component]
pub fn RealizedView(api: ApiClient, refresh_nonce: Signal<u64>) -> Element {
    let mut start_date = use_signal(String::new);
    let mut end_date = use_signal(String::new);
    let mut keyword = use_signal(String::new);
    let mut pnl_filter = use_signal(|| "all".to_string());
    let mut sort_by = use_signal(|| "date_desc".to_string());
    let mut page = use_signal(|| 1u32);

    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);
    let mut total = use_signal(|| 0i64);
    let mut items = use_signal(Vec::<RealizedItem>::new);
    let mut summary = use_signal(RealizedSummaryResponse::default);
    let mut expanded_id = use_signal(|| None::<String>);
    let mut details_cache = use_signal(HashMap::<String, Vec<RealizedDetailItem>>::new);
    let mut trigger_reload = use_signal(|| 0u64);

    let api_load = api.clone();
    use_effect(move || {
        let _sync_tick = refresh_nonce();
        let _manual = trigger_reload();
        let cur_page = page();
        let cur_sort = sort_by();
        let filter = TradeFilter {
            start_date: start_date(),
            end_date: end_date(),
            keyword: keyword(),
            pnl_filter: pnl_filter(),
        };
        let client = api_load.clone();
        spawn(async move {
            loading.set(true);
            error.set(None);
            let (list_res, sum_res) = tokio::join!(
                client.realized_list(&filter, &cur_sort, cur_page, PAGE_SIZE),
                client.realized_summary(&filter.start_date, &filter.end_date),
            );
            match list_res {
                Ok(resp) => {
                    total.set(resp.total);
                    items.set(resp.items);
                }
                Err(e) => error.set(Some(e)),
            }
            if let Ok(s) = sum_res {
                summary.set(s);
            }
            loading.set(false);
        });
    });

    let rows = items();
    let page_pnl: f64 = rows.iter().map(|r| r.pnl).sum();
    let page_cost: f64 = rows.iter().map(|r| r.buy_cost).sum();
    let page_fees: f64 = rows.iter().map(|r| r.total_fee + r.total_tax).sum();
    let page_ret = if page_cost.abs() > 0.01 {
        100.0 * page_pnl / page_cost
    } else {
        0.0
    };
    let total_pages = ((total().max(0) as u32).div_ceil(PAGE_SIZE)).max(1);
    let official_total = summary().total;

    let api_export = api.clone();
    let api_detail = api.clone();

    rsx! {
        div { class: "view-stack",
            // Filter & sort bar
            div { class: "card toolbar",
                div { class: "field-group",
                    label { "起日" }
                    input {
                        class: "input",
                        r#type: "text",
                        placeholder: "YYYY-MM-DD",
                        value: "{start_date}",
                        oninput: move |e| start_date.set(e.value()),
                    }
                }
                div { class: "field-group",
                    label { "迄日" }
                    input {
                        class: "input",
                        r#type: "text",
                        placeholder: "YYYY-MM-DD",
                        value: "{end_date}",
                        oninput: move |e| end_date.set(e.value()),
                    }
                }
                div { class: "field-group",
                    label { "代碼 / 名稱" }
                    input {
                        class: "input",
                        r#type: "text",
                        placeholder: "例如 2330",
                        value: "{keyword}",
                        oninput: move |e| keyword.set(e.value()),
                    }
                }
                div { class: "chip-row",
                    for (key, lbl) in [("all", "全部"), ("win", "獲利"), ("loss", "虧損")] {
                        button {
                            class: if pnl_filter() == key { "chip chip-active" } else { "chip" },
                            onclick: move |_| {
                                pnl_filter.set(key.to_string());
                                page.set(1);
                                trigger_reload += 1;
                            },
                            "{lbl}"
                        }
                    }
                }
                div { class: "chip-row",
                    for (key, lbl) in [
                        ("date_desc", "日期新→舊"),
                        ("pnl_desc", "損益高→低"),
                        ("pnl_asc", "損益低→高"),
                        ("ratio_desc", "報酬率高→低"),
                    ] {
                        button {
                            class: if sort_by() == key { "chip chip-active" } else { "chip" },
                            onclick: move |_| {
                                sort_by.set(key.to_string());
                                page.set(1);
                                trigger_reload += 1;
                            },
                            "{lbl}"
                        }
                    }
                }
                div { class: "chip-row",
                    button {
                        class: "btn btn-primary",
                        disabled: loading(),
                        onclick: move |_| {
                            page.set(1);
                            trigger_reload += 1;
                        },
                        if loading() { "查詢中..." } else { "套用篩選" }
                    }
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| {
                            let client = api_export.clone();
                            let f = TradeFilter {
                                start_date: start_date(),
                                end_date: end_date(),
                                keyword: keyword(),
                                pnl_filter: pnl_filter(),
                            };
                            let s = sort_by();
                            spawn(async move {
                                notice.set(None);
                                error.set(None);
                                match client.realized_list(&f, &s, 1, 2000).await {
                                    Ok(resp) => {
                                        let headers = vec![
                                            "賣出日期".into(),
                                            "代碼".into(),
                                            "名稱".into(),
                                            "股數".into(),
                                            "賣出均價".into(),
                                            "投入成本".into(),
                                            "賣出金額".into(),
                                            "已實現損益".into(),
                                            "報酬率(%)".into(),
                                            "手續費".into(),
                                            "證交稅".into(),
                                            "除息".into(),
                                            "持有天數".into(),
                                        ];
                                        let data_rows: Vec<Vec<String>> = resp
                                            .items
                                            .iter()
                                            .map(|r| {
                                                vec![
                                                    r.date.clone(),
                                                    r.code.clone(),
                                                    r.name.clone(),
                                                    r.quantity.to_string(),
                                                    format!("{:.2}", r.display_sell_price()),
                                                    format!("{:.0}", r.buy_cost),
                                                    format!("{:.0}", r.sell_amount),
                                                    format!("{:.0}", r.pnl),
                                                    format!("{:.2}", r.return_pct),
                                                    format!("{:.0}", r.total_fee),
                                                    format!("{:.0}", r.total_tax),
                                                    format!("{:.0}", r.ex_dividend_amt),
                                                    r.holding_days
                                                        .map(|d| format!("{d:.1}"))
                                                        .unwrap_or_default(),
                                                ]
                                            })
                                            .collect();
                                        match export_csv_file("realized_pnl", headers, data_rows).await {
                                            Ok(p) => notice.set(Some(format!("已匯出 CSV：{}", p.display()))),
                                            Err(msg) => notice.set(Some(msg)),
                                        }
                                    }
                                    Err(e) => error.set(Some(e)),
                                }
                            });
                        },
                        "匯出 CSV"
                    }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            // Summary KPI cards (NO win rate)
            div { class: "kpi-grid kpi-grid-4",
                KpiCard {
                    label: "符合筆數".to_string(),
                    value: format!("{} 筆", fmt_int(total())),
                    sub: format!("第 {} / {} 頁", page(), total_pages),
                }
                KpiCard {
                    label: "本頁合計損益".to_string(),
                    value: fmt_money(page_pnl, true),
                    sub: format!("本頁報酬率 {}", fmt_pct(page_ret, true)),
                    value_class: format!("kpi-val {}", pnl_class(page_pnl)),
                }
                KpiCard {
                    label: "本頁稅費合計".to_string(),
                    value: fmt_money(page_fees, false),
                    sub: format!("本頁成本 {}", fmt_money(page_cost, false)),
                }
                if let Some(ot) = official_total {
                    KpiCard {
                        label: "官方彙總對帳 (list_profit_loss_summary)".to_string(),
                        value: fmt_money(ot.pnl, true),
                        sub: format!(
                            "報酬率 {} ｜ 總股數 {}",
                            fmt_pct(ot.pnl_pct, true),
                            fmt_int(ot.quantity)
                        ),
                        value_class: format!("kpi-val {}", pnl_class(ot.pnl)),
                    }
                } else {
                    KpiCard {
                        label: "官方彙總對帳".to_string(),
                        value: "—".to_string(),
                        sub: "同步已實現彙總後顯示".to_string(),
                    }
                }
            }

            // Realized table with expandable buy-side details
            div { class: "card",
                div { class: "card-head",
                    h3 { "已實現損益明細（點擊列展開買入配對明細）" }
                    div { class: "pager",
                        button {
                            class: "btn btn-ghost",
                            disabled: page() <= 1,
                            onclick: move |_| {
                                page.set(page().saturating_sub(1).max(1));
                                trigger_reload += 1;
                            },
                            "上一頁"
                        }
                        span { class: "mono muted", "{page()} / {total_pages}" }
                        button {
                            class: "btn btn-ghost",
                            disabled: page() >= total_pages,
                            onclick: move |_| {
                                page.set((page() + 1).min(total_pages));
                                trigger_reload += 1;
                            },
                            "下一頁"
                        }
                    }
                }

                div { class: "table-wrap",
                    table { class: "data-table",
                        thead {
                            tr {
                                th { "" }
                                th { "賣出日期" }
                                th { "代碼" }
                                th { "名稱" }
                                th { class: "num", "股數" }
                                th { class: "num", "賣價" }
                                th { class: "num", "投入成本" }
                                th { class: "num", "已實現損益" }
                                th { class: "num", "報酬率" }
                                th { class: "num", "稅費" }
                                th { class: "num", "持有天數" }
                            }
                        }
                        tbody {
                            if rows.is_empty() {
                                tr {
                                    td { colspan: "11", class: "empty-cell", "無符合條件的已實現損益紀錄" }
                                }
                            } else {
                                for r in rows {
                                    {
                                        let row_id = r.id.clone();
                                        let is_open = expanded_id().as_deref() == Some(row_id.as_str());
                                        let details = details_cache().get(&row_id).cloned();
                                        let client = api_detail.clone();
                                        let click_id = row_id.clone();
                                        rsx! {
                                            tr {
                                                key: "pl-{row_id}",
                                                class: if is_open { "row-expanded" } else { "row-clickable" },
                                                onclick: move |_| {
                                                    if expanded_id().as_deref() == Some(click_id.as_str()) {
                                                        expanded_id.set(None);
                                                    } else {
                                                        expanded_id.set(Some(click_id.clone()));
                                                        if !details_cache().contains_key(&click_id) {
                                                            let c = client.clone();
                                                            let id_fetch = click_id.clone();
                                                            spawn(async move {
                                                                if let Ok(list) = c.realized_details(&id_fetch).await {
                                                                    details_cache.write().insert(id_fetch, list);
                                                                }
                                                            });
                                                        }
                                                    }
                                                },
                                                td { class: "mono muted", if is_open { "▼" } else { "▶" } }
                                                td { class: "mono", "{r.date}" }
                                                td { class: "mono bold", "{r.code}" }
                                                td { "{r.name}" }
                                                td { class: "num mono", "{fmt_int(r.quantity)}" }
                                                td { class: "num mono", "{fmt_price(r.display_sell_price())}" }
                                                td { class: "num mono", "{fmt_money(r.buy_cost, false)}" }
                                                td { class: "num mono {pnl_class(r.pnl)}", "{fmt_money(r.pnl, true)}" }
                                                td { class: "num",
                                                    span { class: "{pnl_pill_class(r.return_pct)}", "{fmt_pct(r.return_pct, true)}" }
                                                }
                                                td { class: "num mono muted", "{fmt_money(r.total_fee + r.total_tax, false)}" }
                                                td { class: "num mono",
                                                    {r.holding_days.map(|d| format!("{d:.0}天")).unwrap_or_else(|| "—".to_string())}
                                                }
                                            }
                                            if is_open {
                                                tr { key: "pl-det-{row_id}", class: "detail-row",
                                                    td { colspan: "11",
                                                        div { class: "detail-panel",
                                                            div { class: "detail-title", "買入配對明細（單號：{r.dseq}｜條件：{r.cond}）" }
                                                            match details {
                                                                None => rsx! { div { class: "muted", "載入買入明細中..." } },
                                                                Some(list) if list.is_empty() => rsx! { div { class: "muted", "此筆尚無買入配對明細（請於同步時勾選明細抓取）" } },
                                                                Some(list) => rsx! {
                                                                    table { class: "sub-table",
                                                                        thead {
                                                                            tr {
                                                                                th { "買入日期" }
                                                                                th { class: "num", "股數" }
                                                                                th { class: "num", "買入單價" }
                                                                                th { class: "num", "成本" }
                                                                                th { class: "num", "手續費" }
                                                                                th { class: "num", "證交稅" }
                                                                                th { class: "num", "除息金額" }
                                                                                th { class: "num", "融資息" }
                                                                                th { "類型" }
                                                                            }
                                                                        }
                                                                        tbody {
                                                                            for d in list {
                                                                                tr {
                                                                                    td { class: "mono", "{d.buy_date}" }
                                                                                    td { class: "num mono", "{fmt_int(d.quantity)}" }
                                                                                    td { class: "num mono", "{fmt_price(d.buy_price)}" }
                                                                                    td { class: "num mono", "{fmt_money(d.cost, false)}" }
                                                                                    td { class: "num mono", "{fmt_money(d.fee, false)}" }
                                                                                    td { class: "num mono", "{fmt_money(d.tax, false)}" }
                                                                                    td { class: "num mono", "{fmt_money(d.ex_dividend_amt, false)}" }
                                                                                    td { class: "num mono", "{fmt_money(d.interest, false)}" }
                                                                                    td { "{d.trade_type} {d.cond}" }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                },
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
        }
    }
}
