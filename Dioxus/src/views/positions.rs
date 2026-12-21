//! Tab 3: 持股與交割 (Positions & Settlements) — exact-share positions, expandable buy lots
//! & ex-dividends, DCA vs lot analysis, T+0/T+1/T+2 settlements, account balance & trading limits.

use crate::api::{
    ApiClient, DcaVsLotItem, PositionItem, SettlementItem, TradingLimitsResponse,
};
use crate::format::{
    export_csv_file, fmt_int, fmt_money, fmt_opt_money, fmt_pct, fmt_price, fmt_shares, pnl_class,
    pnl_pill_class,
};
use crate::views::{KpiCard, MessageBanner};
use dioxus::prelude::*;

#[component]
pub fn PositionsView(api: ApiClient, refresh_nonce: Signal<u64>) -> Element {
    let mut keyword = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);
    let mut positions = use_signal(Vec::<PositionItem>::new);
    let mut settlements = use_signal(Vec::<SettlementItem>::new);
    let mut acc_balance = use_signal(|| None::<f64>);
    let mut limits = use_signal(TradingLimitsResponse::default);
    let mut dca_rows = use_signal(Vec::<DcaVsLotItem>::new);
    let mut expanded_code = use_signal(|| None::<String>);
    let mut trigger_reload = use_signal(|| 0u64);

    let api_load = api.clone();
    use_effect(move || {
        let _sync_tick = refresh_nonce();
        let _manual = trigger_reload();
        let kw = keyword();
        let client = api_load.clone();
        spawn(async move {
            loading.set(true);
            error.set(None);
            let (pos_res, bal_res, lim_res, dca_res) = tokio::join!(
                client.positions(&kw),
                client.account_balance(),
                client.account_trading_limits(),
                client.positions_dca_vs_lot(),
            );
            let fetched_bal = bal_res.ok().and_then(|b| b.acc_balance);
            match pos_res {
                Ok(resp) => {
                    positions.set(resp.positions);
                    settlements.set(resp.settlements);
                    acc_balance.set(resp.acc_balance.or(fetched_bal));
                }
                Err(e) => {
                    error.set(Some(e));
                    if fetched_bal.is_some() {
                        acc_balance.set(fetched_bal);
                    }
                }
            }
            if let Ok(l) = lim_res {
                limits.set(l);
            }
            if let Ok(d) = dca_res {
                dca_rows.set(d);
            }
            loading.set(false);
        });
    });

    let list = positions();
    let total_cost: f64 = list.iter().map(|p| p.cost).sum();
    let total_mv: f64 = list.iter().map(|p| p.market_value).sum();
    let total_pnl: f64 = list.iter().map(|p| p.pnl).sum();
    let total_div: f64 = list.iter().map(|p| p.ex_dividends).sum();
    let total_ret_div = if total_cost > 0.01 {
        100.0 * (total_pnl + total_div) / total_cost
    } else {
        0.0
    };
    let lim = limits();
    let settle_list = settlements();
    let dca_list = dca_rows();

    rsx! {
        div { class: "view-stack",
            // Toolbar
            div { class: "card toolbar",
                div { class: "field-group",
                    label { "篩選持股" }
                    input {
                        class: "input",
                        r#type: "text",
                        placeholder: "代碼或股票名稱",
                        value: "{keyword}",
                        oninput: move |e| keyword.set(e.value()),
                    }
                }
                div { class: "chip-row",
                    button {
                        class: "btn btn-primary",
                        disabled: loading(),
                        onclick: move |_| trigger_reload += 1,
                        if loading() { "載入中..." } else { "重新載入" }
                    }
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| {
                            let snapshot = positions();
                            spawn(async move {
                                let headers = vec![
                                    "代碼".into(),
                                    "名稱".into(),
                                    "股數".into(),
                                    "均價".into(),
                                    "現價".into(),
                                    "總成本".into(),
                                    "總市值".into(),
                                    "未實現損益".into(),
                                    "報酬率(%)".into(),
                                    "累計除息".into(),
                                ];
                                let rows: Vec<Vec<String>> = snapshot
                                    .iter()
                                    .map(|p| {
                                        vec![
                                            p.code.clone(),
                                            p.name.clone(),
                                            p.quantity.to_string(),
                                            format!("{:.2}", p.display_avg_price()),
                                            format!("{:.2}", p.last_price),
                                            format!("{:.0}", p.cost),
                                            format!("{:.0}", p.market_value),
                                            format!("{:.0}", p.pnl),
                                            format!("{:.2}", p.return_pct),
                                            format!("{:.0}", p.ex_dividends),
                                        ]
                                    })
                                    .collect();
                                match export_csv_file("positions", headers, rows).await {
                                    Ok(p) => notice.set(Some(format!("已匯出持股 CSV：{}", p.display()))),
                                    Err(msg) => notice.set(Some(msg)),
                                }
                            });
                        },
                        "匯出持股 CSV"
                    }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            // Summary KPIs
            div { class: "kpi-grid kpi-grid-4",
                KpiCard {
                    label: "目前持股總市值".to_string(),
                    value: fmt_money(total_mv, false),
                    sub: format!("{} 檔 ｜ 總成本 {}", list.len(), fmt_money(total_cost, false)),
                }
                KpiCard {
                    label: "未實現總損益".to_string(),
                    value: fmt_money(total_pnl, true),
                    sub: format!(
                        "含息損益 {} ({})",
                        fmt_money(total_pnl + total_div, true),
                        fmt_pct(total_ret_div, true)
                    ),
                    value_class: format!("kpi-val {}", pnl_class(total_pnl)),
                }
                KpiCard {
                    label: "累計除息金額".to_string(),
                    value: fmt_money(total_div, false),
                    sub: "來自 list_position_detail(unit=Share)".to_string(),
                }
                KpiCard {
                    label: "交割銀行餘額".to_string(),
                    value: fmt_opt_money(acc_balance(), false),
                    sub: "永豐銀行 / 分戶帳唯讀查詢".to_string(),
                }
            }

            // Settlements T+0/T+1/T+2 + Trading Limits side-by-side
            div { class: "split-2",
                div { class: "card",
                    div { class: "card-head",
                        h3 { "交割款日曆（T / T+1 / T+2）" }
                        span { class: "muted", "正值為應收、負值為應付" }
                    }
                    if settle_list.is_empty() {
                        div { class: "muted", "目前無待交割資料" }
                    } else {
                        div { class: "settle-grid",
                            for s in settle_list {
                                div { class: "settle-box", key: "t-{s.t_day}",
                                    div { class: "muted", "T+{s.t_day} ({s.date})" }
                                    div { class: "mono bold {pnl_class(s.amount)}", "{fmt_money(s.amount, true)}" }
                                }
                            }
                        }
                    }
                }
                div { class: "card",
                    div { class: "card-head",
                        h3 { "電子／資券交易額度" }
                        if lim.stale {
                            span { class: "pill pill-warn", "盤外快取（僅 08:30–15:00 更新）" }
                        } else {
                            span { class: "pill pill-brand", "已更新 {lim.updated_at}" }
                        }
                    }
                    div { class: "limits-grid",
                        div { class: "limit-item",
                            div { class: "muted", "電子額度可用 / 總額" }
                            div { class: "mono bold", "{fmt_int(lim.trading_available)} / {fmt_int(lim.trading_limit)}" }
                        }
                        div { class: "limit-item",
                            div { class: "muted", "融資額度可用 / 總額" }
                            div { class: "mono bold", "{fmt_int(lim.margin_available)} / {fmt_int(lim.margin_limit)}" }
                        }
                        div { class: "limit-item",
                            div { class: "muted", "融券額度可用 / 總額" }
                            div { class: "mono bold", "{fmt_int(lim.short_available)} / {fmt_int(lim.short_limit)}" }
                        }
                    }
                }
            }

            // Positions table with expandable buy lots
            div { class: "card",
                div { class: "card-head",
                    h3 { "現股精確持股明細（點擊列展開分批買入與除息）" }
                    span { class: "muted", "unit = Share（含零股與定期定額）" }
                }
                div { class: "table-wrap",
                    table { class: "data-table",
                        thead {
                            tr {
                                th { "" }
                                th { "代碼" }
                                th { "名稱 / 標記" }
                                th { class: "num", "精確股數" }
                                th { class: "num", "均價" }
                                th { class: "num", "現價" }
                                th { class: "num", "總成本" }
                                th { class: "num", "總市值" }
                                th { class: "num", "未實現損益" }
                                th { class: "num", "報酬率" }
                                th { class: "num", "累計除息" }
                            }
                        }
                        tbody {
                            if list.is_empty() {
                                tr {
                                    td { colspan: "11", class: "empty-cell", "目前無持股資料" }
                                }
                            } else {
                                for p in list {
                                    {
                                        let code_key = p.code.clone();
                                        let click_code = p.code.clone();
                                        let is_open = expanded_code().as_deref() == Some(code_key.as_str());
                                        let lots = p.lots.clone();
                                        rsx! {
                                            tr {
                                                key: "pos-{code_key}",
                                                class: if is_open { "row-expanded" } else { "row-clickable" },
                                                onclick: move |_| {
                                                    if expanded_code().as_deref() == Some(click_code.as_str()) {
                                                        expanded_code.set(None);
                                                    } else {
                                                        expanded_code.set(Some(click_code.clone()));
                                                    }
                                                },
                                                td { class: "mono muted", if is_open { "▼" } else { "▶" } }
                                                td { class: "mono bold", "{p.code}" }
                                                td {
                                                    span { "{p.name} " }
                                                    if p.is_punish {
                                                        span { class: "pill pill-up", "處置" }
                                                    }
                                                    if p.is_notice {
                                                        span { class: "pill pill-warn", "注意" }
                                                    }
                                                }
                                                td { class: "num mono", "{fmt_shares(p.quantity)}" }
                                                td { class: "num mono", "{fmt_price(p.display_avg_price())}" }
                                                td { class: "num mono", "{fmt_price(p.last_price)}" }
                                                td { class: "num mono", "{fmt_money(p.cost, false)}" }
                                                td { class: "num mono", "{fmt_money(p.market_value, false)}" }
                                                td { class: "num mono {pnl_class(p.pnl)}", "{fmt_money(p.pnl, true)}" }
                                                td { class: "num",
                                                    span { class: "{pnl_pill_class(p.return_pct)}", "{fmt_pct(p.return_pct, true)}" }
                                                }
                                                td { class: "num mono", "{fmt_money(p.ex_dividends, false)}" }
                                            }
                                            if is_open {
                                                tr { key: "pos-lots-{code_key}", class: "detail-row",
                                                    td { colspan: "11",
                                                        div { class: "detail-panel",
                                                            div { class: "detail-title", "{p.code} {p.name} 分批買入明細（共 {lots.len()} 筆）" }
                                                            if lots.is_empty() {
                                                                div { class: "muted", "尚無分批明細資料（請同步持股明細）" }
                                                            } else {
                                                                table { class: "sub-table",
                                                                    thead {
                                                                        tr {
                                                                            th { "買入日" }
                                                                            th { class: "num", "股數" }
                                                                            th { class: "num", "估算單價" }
                                                                            th { class: "num", "該筆成本" }
                                                                            th { class: "num", "目前市值" }
                                                                            th { class: "num", "未實現損益" }
                                                                            th { class: "num", "手續費" }
                                                                            th { class: "num", "除息" }
                                                                            th { class: "num", "融資息" }
                                                                        }
                                                                    }
                                                                    tbody {
                                                                        for lot in lots {
                                                                            {
                                                                                let unit_p = if lot.avg_buy_price > 0.0 {
                                                                                    lot.avg_buy_price
                                                                                } else if lot.quantity > 0 {
                                                                                    lot.cost / lot.quantity as f64
                                                                                } else {
                                                                                    0.0
                                                                                };
                                                                                rsx! {
                                                                                    tr {
                                                                                        td { class: "mono", "{lot.display_date()}" }
                                                                                        td { class: "num mono", "{fmt_int(lot.quantity)}" }
                                                                                        td { class: "num mono", "{fmt_price(unit_p)}" }
                                                                                        td { class: "num mono", "{fmt_money(lot.cost, false)}" }
                                                                                        td { class: "num mono", "{fmt_money(lot.market_value, false)}" }
                                                                                        td { class: "num mono {pnl_class(lot.pnl)}", "{fmt_money(lot.pnl, true)}" }
                                                                                        td { class: "num mono", "{fmt_money(lot.fee, false)}" }
                                                                                        td { class: "num mono", "{fmt_money(lot.ex_dividends, false)}" }
                                                                                        td { class: "num mono", "{fmt_money(lot.interest, false)}" }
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
                    }
                }
            }

            // DCA / Odd-lot vs Round-lot comparison table
            if !dca_list.is_empty() {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "零股／定期定額 vs 整張成本比較" }
                        span { class: "muted", "DuckDB 2.0+ 彙總（含息報酬）" }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "代碼" }
                                    th { "名稱" }
                                    th { "買入類型" }
                                    th { class: "num", "次數" }
                                    th { class: "num", "總股數" }
                                    th { class: "num", "總成本" }
                                    th { class: "num", "平均成本" }
                                    th { class: "num", "含息損益" }
                                    th { class: "num", "含息報酬率" }
                                }
                            }
                            tbody {
                                for item in dca_list {
                                    tr { key: "{item.code}-{item.buy_type}",
                                        td { class: "mono bold", "{item.code}" }
                                        td { "{item.name}" }
                                        td { span { class: "pill pill-neutral", "{item.buy_type}" } }
                                        td { class: "num mono", "{fmt_int(item.buy_count)}" }
                                        td { class: "num mono", "{fmt_int(item.total_shares)}" }
                                        td { class: "num mono", "{fmt_money(item.total_cost, false)}" }
                                        td { class: "num mono", "{fmt_price(item.avg_cost)}" }
                                        td { class: "num mono {pnl_class(item.total_pnl_with_div)}", "{fmt_money(item.total_pnl_with_div, true)}" }
                                        td { class: "num mono {pnl_class(item.return_pct_with_div)}", "{fmt_pct(item.return_pct_with_div, true)}" }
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
