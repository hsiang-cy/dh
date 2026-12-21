//! Tab 1: 總覽 (Overview) — KPI cards WITHOUT win rate, monthly SVG bar chart,
//! net-worth snapshot summary, and symbol ranking table.

use crate::api::{
    ApiClient, MonthlyPnlItem, NetWorthPoint, OverviewKpis, RiskRadarItem, SettlementItem,
    SymbolPnlItem, TradeFilter,
};
use crate::charts::MonthlyPnlChart;
use crate::format::{days_ago_ymd, fmt_int, fmt_money, fmt_opt_money, fmt_pct, pnl_class, today_ymd, ytd_start_ymd};
use crate::views::{KpiCard, MessageBanner};
use dioxus::prelude::*;

#[component]
pub fn OverviewView(api: ApiClient, refresh_nonce: Signal<u64>) -> Element {
    let mut start_date = use_signal(String::new);
    let mut end_date = use_signal(String::new);
    let mut keyword = use_signal(String::new);
    let mut pnl_filter = use_signal(|| "all".to_string());

    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut kpis = use_signal(OverviewKpis::default);
    let mut monthly = use_signal(Vec::<MonthlyPnlItem>::new);
    let mut symbols = use_signal(Vec::<SymbolPnlItem>::new);
    let mut net_worth = use_signal(Vec::<NetWorthPoint>::new);
    let mut settlements = use_signal(Vec::<SettlementItem>::new);
    let mut risk_alerts = use_signal(Vec::<RiskRadarItem>::new);

    let api_load = api.clone();
    let mut trigger_reload = use_signal(|| 0u64);

    use_effect(move || {
        let _sync_tick = refresh_nonce();
        let _manual_tick = trigger_reload();
        let client = api_load.clone();
        let filter = TradeFilter {
            start_date: start_date(),
            end_date: end_date(),
            keyword: keyword(),
            pnl_filter: pnl_filter(),
        };
        spawn(async move {
            loading.set(true);
            error.set(None);
            let (k_res, m_res, s_res, nw_res, st_res, r_res) = tokio::join!(
                client.overview_kpis(&filter),
                client.overview_monthly(&filter),
                client.overview_symbols(&filter),
                client.overview_net_worth(),
                client.account_settlements(),
                client.risk_radar(),
            );
            match k_res {
                Ok(v) => kpis.set(v),
                Err(e) => error.set(Some(e)),
            }
            if let Ok(v) = m_res {
                monthly.set(v);
            }
            if let Ok(v) = s_res {
                symbols.set(v);
            }
            if let Ok(v) = nw_res {
                net_worth.set(v);
            }
            if let Ok(v) = st_res {
                settlements.set(v);
            }
            if let Ok(v) = r_res {
                let flagged = v
                    .into_iter()
                    .filter(|item| {
                        !item.punish.is_empty()
                            || !item.notice.is_empty()
                            || item.trading_suspended != 0
                    })
                    .collect();
                risk_alerts.set(flagged);
            }
            loading.set(false);
        });
    });

    let k = kpis();
    let pnl_cls = format!("kpi-val {}", pnl_class(k.total_pnl));
    let ret_cls = format!("kpi-val {}", pnl_class(k.total_return_pct));
    let unreal_cls = format!("kpi-val {}", pnl_class(k.pos_unrealized_pnl));
    let total_fees = k.total_fee + k.total_tax;
    let pf_text = k
        .profit_factor
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "—".to_string());
    let hold_text = k
        .avg_holding_days
        .map(|v| format!("{v:.1} 天"))
        .unwrap_or_else(|| "—".to_string());
    let est_assets = k.acc_balance.unwrap_or(0.0) + k.pos_market_value;
    let next_settle: f64 = settlements().iter().map(|s| s.amount).sum();
    let alerts = risk_alerts();
    let nw_rows = net_worth();

    rsx! {
        div { class: "view-stack",
            // Risk banner if any held/watched stock is under punish/notice
            if !alerts.is_empty() {
                div { class: "banner banner-warn",
                    strong { "監理風險提示：" }
                    for a in alerts.iter().take(6) {
                        span { class: "pill pill-warn",
                            "{a.code} {a.name} {a.punish} {a.notice}"
                        }
                    }
                }
            }

            // Filter bar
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
                        placeholder: "例如 2330 或 台積電",
                        value: "{keyword}",
                        oninput: move |e| keyword.set(e.value()),
                    }
                }
                div { class: "chip-row",
                    for (code, label) in [("all", "全部"), ("win", "僅獲利"), ("loss", "僅虧損")] {
                        button {
                            class: if pnl_filter() == code { "chip chip-active" } else { "chip" },
                            onclick: move |_| {
                                pnl_filter.set(code.to_string());
                                trigger_reload += 1;
                            },
                            "{label}"
                        }
                    }
                }
                div { class: "chip-row",
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            start_date.set(days_ago_ymd(90));
                            end_date.set(today_ymd());
                            trigger_reload += 1;
                        },
                        "近 3 月"
                    }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            start_date.set(ytd_start_ymd());
                            end_date.set(today_ymd());
                            trigger_reload += 1;
                        },
                        "今年以來"
                    }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            start_date.set(String::new());
                            end_date.set(String::new());
                            keyword.set(String::new());
                            pnl_filter.set("all".to_string());
                            trigger_reload += 1;
                        },
                        "全部期間"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: loading(),
                        onclick: move |_| trigger_reload += 1,
                        if loading() { "載入中..." } else { "查詢" }
                    }
                }
            }

            MessageBanner { error: error() }

            // 6 KPI Cards — STRICTLY NO WIN RATE!
            div { class: "kpi-grid",
                KpiCard {
                    label: "已實現總損益 (TWD)".to_string(),
                    value: fmt_money(k.total_pnl, true),
                    sub: format!("{} 筆交易 / {} 檔標的", fmt_int(k.trade_count), fmt_int(k.symbol_count)),
                    value_class: pnl_cls,
                }
                KpiCard {
                    label: "總報酬率 / 盈虧比".to_string(),
                    value: fmt_pct(k.total_return_pct, true),
                    sub: format!("投入成本 {} ｜ 盈虧比 {pf_text}", fmt_money(k.total_cost, false)),
                    value_class: ret_cls,
                }
                KpiCard {
                    label: "毛利 / 毛損統計".to_string(),
                    value: format!("{} / {}", fmt_money(k.gross_profit, true), fmt_money(k.gross_loss, true)),
                    sub: format!(
                        "均獲利 {} ｜ 均虧損 {}",
                        fmt_opt_money(k.avg_win, true),
                        fmt_opt_money(k.avg_loss, true)
                    ),
                }
                KpiCard {
                    label: "平均持有天數 / 稅費".to_string(),
                    value: hold_text,
                    sub: format!(
                        "手續費 {} + 證交稅 {} = {}",
                        fmt_money(k.total_fee, false),
                        fmt_money(k.total_tax, false),
                        fmt_money(total_fees, false)
                    ),
                }
                KpiCard {
                    label: "目前持股未實現損益".to_string(),
                    value: fmt_money(k.pos_unrealized_pnl, true),
                    sub: format!(
                        "{} 檔 ｜ 市值 {} ｜ 累計除息 {}",
                        fmt_int(k.pos_count),
                        fmt_money(k.pos_market_value, false),
                        fmt_money(k.pos_ex_dividends, false)
                    ),
                    value_class: unreal_cls,
                }
                KpiCard {
                    label: "銀行餘額 / 總資產估算".to_string(),
                    value: fmt_opt_money(k.acc_balance, false),
                    sub: format!(
                        "總資產約 {} ｜ 待交割合計 {}",
                        fmt_money(est_assets, false),
                        fmt_money(next_settle, true)
                    ),
                }
            }

            // Monthly SVG Bar Chart
            div { class: "card",
                div { class: "card-head",
                    h3 { "月度已實現損益與累計走勢" }
                    span { class: "muted", "台股語意：紅賺 / 綠賠（純 Rust 內聯 SVG）" }
                }
                MonthlyPnlChart { items: monthly() }
            }

            // Symbol ranking table
            div { class: "card",
                div { class: "card-head",
                    h3 { "各標的已實現損益排行" }
                    span { class: "muted", "共 {symbols().len()} 檔標的" }
                }
                div { class: "table-wrap",
                    table { class: "data-table",
                        thead {
                            tr {
                                th { "代碼" }
                                th { "名稱" }
                                th { class: "num", "次數" }
                                th { class: "num", "總股數" }
                                th { class: "num", "投入成本" }
                                th { class: "num", "已實現損益" }
                                th { class: "num", "報酬率" }
                                th { class: "num", "均持有天數" }
                                th { class: "num", "稅費合計" }
                            }
                        }
                        tbody {
                            if symbols().is_empty() {
                                tr {
                                    td { colspan: "9", class: "empty-cell", "尚無標的損益資料" }
                                }
                            } else {
                                for row in symbols() {
                                    tr { key: "{row.code}",
                                        td { class: "mono bold", "{row.code}" }
                                        td { "{row.name}" }
                                        td { class: "num mono", "{fmt_int(row.trades)}" }
                                        td { class: "num mono", "{fmt_int(row.shares)}" }
                                        td { class: "num mono", "{fmt_money(row.buy_cost, false)}" }
                                        td { class: "num mono {pnl_class(row.pnl)}", "{fmt_money(row.pnl, true)}" }
                                        td { class: "num mono {pnl_class(row.return_pct)}", "{fmt_pct(row.return_pct, true)}" }
                                        td { class: "num mono",
                                            {row.avg_holding_days.map(|d| format!("{d:.1}")).unwrap_or_else(|| "—".to_string())}
                                        }
                                        td { class: "num mono muted", "{fmt_money(row.fees_and_tax, false)}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Recent net worth snapshots
            if !nw_rows.is_empty() {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "近期資產快照紀錄" }
                        span { class: "muted", "最近 {nw_rows.len().min(10)} 筆" }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "日期" }
                                    th { class: "num", "銀行餘額" }
                                    th { class: "num", "持股成本" }
                                    th { class: "num", "持股市值" }
                                    th { class: "num", "未實現損益" }
                                    th { class: "num", "累計除息" }
                                    th { class: "num", "總資產估算" }
                                }
                            }
                            tbody {
                                for pt in nw_rows.iter().take(10) {
                                    tr { key: "{pt.snapshot_date}",
                                        td { class: "mono", "{pt.snapshot_date}" }
                                        td { class: "num mono", "{fmt_money(pt.acc_balance, false)}" }
                                        td { class: "num mono", "{fmt_money(pt.total_cost, false)}" }
                                        td { class: "num mono", "{fmt_money(pt.total_market_value, false)}" }
                                        td { class: "num mono {pnl_class(pt.total_unrealized_pnl)}", "{fmt_money(pt.total_unrealized_pnl, true)}" }
                                        td { class: "num mono", "{fmt_money(pt.total_ex_dividends, false)}" }
                                        td { class: "num mono bold", "{fmt_money(pt.acc_balance + pt.total_market_value, false)}" }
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
