//! Tab 4: 市場掃描與自選 (Market Scanners, Daily Quotes & SQLite Watchlist CRUD + Batch Snapshots).

use crate::api::{
    ApiClient, DailyQuoteItem, MarketSnapshot, ScannerItem, SnapshotTarget, WatchlistGroup,
};
use crate::format::{
    fmt_int, fmt_opt_pct, fmt_opt_price, fmt_pct, fmt_price, fmt_yi, pnl_class,
};
use crate::views::MessageBanner;
use dioxus::prelude::*;

const SCANNER_TYPES: [(&str, &str); 6] = [
    ("ChangePercentRank", "漲跌幅排行"),
    ("ChangePriceRank", "漲跌價排行"),
    ("DayRangeRank", "當日振幅排行"),
    ("VolumeRank", "成交量排行"),
    ("AmountRank", "成交金額排行"),
    ("TickCountRank", "成交筆數排行"),
];

#[component]
pub fn MarketView(api: ApiClient, refresh_nonce: Signal<u64>) -> Element {
    let mut sub_tab = use_signal(|| "watchlist".to_string()); // "watchlist" | "scanners" | "daily_quotes"
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);
    let mut loading = use_signal(|| false);

    // Watchlists state
    let mut watchlists = use_signal(Vec::<WatchlistGroup>::new);
    let mut active_wl_id = use_signal(|| None::<i64>);
    let mut new_wl_name = use_signal(String::new);
    let mut add_region = use_signal(|| "TW".to_string());
    let mut add_sec_type = use_signal(|| "STK".to_string());
    let mut add_code = use_signal(String::new);
    let mut wl_reload = use_signal(|| 0u64);

    // Scanners state
    let mut scanner_type = use_signal(|| "AmountRank".to_string());
    let mut scanner_desc = use_signal(|| true);
    let mut scanner_date = use_signal(String::new);
    let mut scanner_rows = use_signal(Vec::<ScannerItem>::new);

    // Daily quotes state
    let mut dq_date = use_signal(String::new);
    let mut dq_min_yi = use_signal(|| "1".to_string());
    let mut dq_min_amp = use_signal(|| "0".to_string());
    let mut dq_keyword = use_signal(String::new);
    let mut dq_sort = use_signal(|| "amount_desc".to_string());
    let mut dq_rows = use_signal(Vec::<DailyQuoteItem>::new);

    let api_wl = api.clone();
    use_effect(move || {
        let _sync_tick = refresh_nonce();
        let _r = wl_reload();
        let client = api_wl.clone();
        spawn(async move {
            match client.watchlists().await {
                Ok(groups) => {
                    if active_wl_id().is_none() {
                        if let Some(first) = groups.first() {
                            active_wl_id.set(Some(first.id));
                        }
                    }
                    watchlists.set(groups);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    });

    let groups = watchlists();
    let active_group = groups
        .iter()
        .find(|g| Some(g.id) == active_wl_id())
        .or_else(|| groups.first())
        .cloned();

    let api_create_wl = api.clone();
    let api_del_wl = api.clone();
    let api_add_item = api.clone();
    let api_del_item = api.clone();
    let api_snap = api.clone();
    let api_scan = api.clone();
    let api_scan_refresh = api.clone();
    let api_dq = api.clone();

    let filtered_dq: Vec<DailyQuoteItem> = {
        let kw = dq_keyword().trim().to_uppercase();
        dq_rows()
            .into_iter()
            .filter(|q| {
                kw.is_empty()
                    || q.code.to_uppercase().contains(&kw)
                    || q.name.to_uppercase().contains(&kw)
            })
            .collect()
    };

    rsx! {
        div { class: "view-stack",
            // Sub-tab switcher
            div { class: "card toolbar",
                div { class: "chip-row",
                    for (key, lbl) in [
                        ("watchlist", "本地自選股與批次快照 (SQLite)"),
                        ("scanners", "6 種市場掃描排行"),
                        ("daily_quotes", "全市場盤後日行情 (daily_quotes)"),
                    ] {
                        button {
                            class: if sub_tab() == key { "chip chip-active" } else { "chip" },
                            onclick: move |_| sub_tab.set(key.to_string()),
                            "{lbl}"
                        }
                    }
                }
            }

            MessageBanner { error: error(), notice: notice() }

            if sub_tab() == "watchlist" {
                // Watchlist groups management
                div { class: "card",
                    div { class: "card-head",
                        h3 { "SQLite 本地自選群組（支援台股 / 美股 / 指數混編）" }
                        span { class: "muted", "唯讀金鑰不支援伺服器自選，統一保存於本機 SQLite" }
                    }
                    div { class: "toolbar-inline",
                        div { class: "chip-row",
                            for g in groups.iter() {
                                {
                                    let gid = g.id;
                                    let is_act = active_group.as_ref().map(|x| x.id) == Some(gid);
                                    rsx! {
                                        button {
                                            key: "wl-{gid}",
                                            class: if is_act { "chip chip-active" } else { "chip" },
                                            onclick: move |_| active_wl_id.set(Some(gid)),
                                            "{g.name} ({g.items.len()})"
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "inline-form",
                            input {
                                class: "input",
                                r#type: "text",
                                placeholder: "新群組名稱（例：核心觀察）",
                                value: "{new_wl_name}",
                                oninput: move |e| new_wl_name.set(e.value()),
                            }
                            button {
                                class: "btn btn-primary",
                                onclick: move |_| {
                                    let name = new_wl_name().trim().to_string();
                                    if name.is_empty() {
                                        return;
                                    }
                                    let client = api_create_wl.clone();
                                    spawn(async move {
                                        error.set(None);
                                        match client.create_watchlist(&name).await {
                                            Ok(_) => {
                                                new_wl_name.set(String::new());
                                                notice.set(Some(format!("已新增自選群組：{name}")));
                                                wl_reload += 1;
                                            }
                                            Err(e) => error.set(Some(e)),
                                        }
                                    });
                                },
                                "新增群組"
                            }
                            if let Some(ref cur) = active_group {
                                {
                                    let del_id = cur.id;
                                    let del_name = cur.name.clone();
                                    rsx! {
                                        button {
                                            class: "btn btn-danger-ghost",
                                            onclick: move |_| {
                                                let client = api_del_wl.clone();
                                                let dn = del_name.clone();
                                                spawn(async move {
                                                    error.set(None);
                                                    match client.delete_watchlist(del_id).await {
                                                        Ok(_) => {
                                                            active_wl_id.set(None);
                                                            notice.set(Some(format!("已刪除自選群組：{dn}")));
                                                            wl_reload += 1;
                                                        }
                                                        Err(e) => error.set(Some(e)),
                                                    }
                                                });
                                            },
                                            "刪除此群組"
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if let Some(cur) = active_group {
                        {
                            let gid = cur.id;
                            let batch_targets: Vec<SnapshotTarget> = cur
                                .items
                                .iter()
                                .map(|it| SnapshotTarget {
                                    region: it.region.clone(),
                                    security_type: it.security_type.clone(),
                                    code: it.code.clone(),
                                })
                                .collect();
                            rsx! {
                                div { class: "toolbar-inline",
                                    div { class: "chip-row",
                                        for r in ["TW", "US"] {
                                            button {
                                                class: if add_region() == r { "chip chip-active" } else { "chip" },
                                                onclick: move |_| add_region.set(r.to_string()),
                                                "{r}"
                                            }
                                        }
                                        for st in ["STK", "IND"] {
                                            button {
                                                class: if add_sec_type() == st { "chip chip-active" } else { "chip" },
                                                onclick: move |_| add_sec_type.set(st.to_string()),
                                                "{st}"
                                            }
                                        }
                                    }
                                    div { class: "inline-form",
                                        input {
                                            class: "input",
                                            r#type: "text",
                                            placeholder: "代碼（2330 / IX0001 / AAPL / NDX）",
                                            value: "{add_code}",
                                            oninput: move |e| add_code.set(e.value()),
                                        }
                                        button {
                                            class: "btn btn-primary",
                                            onclick: move |_| {
                                                let code = add_code().trim().to_uppercase();
                                                if code.is_empty() {
                                                    return;
                                                }
                                                let client = api_add_item.clone();
                                                let r = add_region();
                                                let st = add_sec_type();
                                                spawn(async move {
                                                    error.set(None);
                                                    match client.add_watchlist_item(gid, &r, &st, &code).await {
                                                        Ok(_) => {
                                                            add_code.set(String::new());
                                                            notice.set(Some(format!("已加入 {r}/{st} {code}")));
                                                            wl_reload += 1;
                                                        }
                                                        Err(e) => error.set(Some(e)),
                                                    }
                                                });
                                            },
                                            "加入標的"
                                        }
                                        button {
                                            class: "btn btn-secondary",
                                            disabled: loading() || batch_targets.is_empty(),
                                            onclick: move |_| {
                                                let client = api_snap.clone();
                                                let targets = batch_targets.clone();
                                                spawn(async move {
                                                    loading.set(true);
                                                    error.set(None);
                                                    match client.refresh_snapshots(&targets).await {
                                                        Ok(snaps) => {
                                                            notice.set(Some(format!(
                                                                "已批次更新 {} 檔最新快照",
                                                                snaps.len()
                                                            )));
                                                            wl_reload += 1;
                                                        }
                                                        Err(e) => error.set(Some(e)),
                                                    }
                                                    loading.set(false);
                                                });
                                            },
                                            if loading() { "更新中..." } else { "單鍵更新批次快照" }
                                        }
                                    }
                                }

                                div { class: "table-wrap",
                                    table { class: "data-table",
                                        thead {
                                            tr {
                                                th { "市場" }
                                                th { "代碼" }
                                                th { "名稱" }
                                                th { class: "num", "成交價" }
                                                th { class: "num", "漲跌" }
                                                th { class: "num", "漲跌幅" }
                                                th { class: "num", "開 / 高 / 低" }
                                                th { class: "num", "總量" }
                                                th { class: "num", "量比" }
                                                th { "操作" }
                                            }
                                        }
                                        tbody {
                                            if cur.items.is_empty() {
                                                tr {
                                                    td { colspan: "10", class: "empty-cell", "此自選群組尚無標的，請在上方輸入代碼加入" }
                                                }
                                            } else {
                                                for it in cur.items.iter() {
                                                    {
                                                        let snap: MarketSnapshot = it.snapshot.clone().unwrap_or_default();
                                                        let chg = snap.change_price.unwrap_or(0.0);
                                                        let chg_r = snap.change_rate.unwrap_or(0.0);
                                                        let rm_code = it.code.clone();
                                                        let c_del = api_del_item.clone();
                                                        rsx! {
                                                            tr { key: "{it.region}-{it.code}",
                                                                td { span { class: "pill pill-neutral", "{it.region}/{it.security_type}" } }
                                                                td { class: "mono bold", "{it.code}" }
                                                                td { "{it.name}" }
                                                                td { class: "num mono bold {pnl_class(chg)}", "{fmt_opt_price(snap.close)}" }
                                                                td { class: "num mono {pnl_class(chg)}", "{fmt_opt_price(snap.change_price)}" }
                                                                td { class: "num mono {pnl_class(chg_r)}", "{fmt_opt_pct(snap.change_rate, true)}" }
                                                                td { class: "num mono muted",
                                                                    "{fmt_opt_price(snap.open)} / {fmt_opt_price(snap.high)} / {fmt_opt_price(snap.low)}"
                                                                }
                                                                td { class: "num mono",
                                                                    {snap.total_volume.map(fmt_int).unwrap_or_else(|| "—".to_string())}
                                                                }
                                                                td { class: "num mono", "{fmt_opt_price(snap.volume_ratio)}" }
                                                                td {
                                                                    button {
                                                                        class: "btn btn-ghost",
                                                                        onclick: move |_| {
                                                                            let client = c_del.clone();
                                                                            let code_rm = rm_code.clone();
                                                                            spawn(async move {
                                                                                if let Err(e) = client.remove_watchlist_item(gid, &code_rm).await {
                                                                                    error.set(Some(e));
                                                                                } else {
                                                                                    wl_reload += 1;
                                                                                }
                                                                            });
                                                                        },
                                                                        "移除"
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
                    } else {
                        div { class: "muted", "尚無自選群組，請先建立第一個群組。" }
                    }
                }
            }

            if sub_tab() == "scanners" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "Shioaji 6 大市場掃描排行榜" }
                        span { class: "muted", "已自動修正 Shioaji ascending=True 降冪語意" }
                    }
                    div { class: "toolbar-inline",
                        div { class: "chip-row",
                            for (st, lbl) in SCANNER_TYPES {
                                button {
                                    class: if scanner_type() == st { "chip chip-active" } else { "chip" },
                                    onclick: move |_| scanner_type.set(st.to_string()),
                                    "{lbl}"
                                }
                            }
                        }
                        div { class: "inline-form",
                            input {
                                class: "input",
                                r#type: "text",
                                placeholder: "日期 YYYY-MM-DD（可空白）",
                                value: "{scanner_date}",
                                oninput: move |e| scanner_date.set(e.value()),
                            }
                            button {
                                class: "chip",
                                onclick: move |_| scanner_desc.set(!scanner_desc()),
                                if scanner_desc() { "排序：由大到小" } else { "排序：由小到大" }
                            }
                            button {
                                class: "btn btn-primary",
                                disabled: loading(),
                                onclick: move |_| {
                                    let client = api_scan.clone();
                                    let st = scanner_type();
                                    let d = scanner_date();
                                    let desc = scanner_desc();
                                    spawn(async move {
                                        loading.set(true);
                                        error.set(None);
                                        match client.scanners(&st, &d, 50, desc, false).await {
                                            Ok(rows) => scanner_rows.set(rows),
                                            Err(e) => error.set(Some(e)),
                                        }
                                        loading.set(false);
                                    });
                                },
                                "讀取快取"
                            }
                            button {
                                class: "btn btn-secondary",
                                disabled: loading(),
                                onclick: move |_| {
                                    let client = api_scan_refresh.clone();
                                    let st = scanner_type();
                                    let d = scanner_date();
                                    let desc = scanner_desc();
                                    spawn(async move {
                                        loading.set(true);
                                        error.set(None);
                                        match client.scanners(&st, &d, 50, desc, true).await {
                                            Ok(rows) => {
                                                notice.set(Some(format!("已即時更新 {} 筆掃描排行", rows.len())));
                                                scanner_rows.set(rows);
                                            }
                                            Err(e) => error.set(Some(e)),
                                        }
                                        loading.set(false);
                                    });
                                },
                                "線上更新排行"
                            }
                        }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { class: "num", "#" }
                                    th { "代碼" }
                                    th { "名稱" }
                                    th { class: "num", "收盤/現價" }
                                    th { class: "num", "漲跌價" }
                                    th { class: "num", "振幅" }
                                    th { class: "num", "總量" }
                                    th { class: "num", "成交金額" }
                                    th { class: "num", "量比" }
                                    th { class: "num", "排行指標值" }
                                }
                            }
                            tbody {
                                if scanner_rows().is_empty() {
                                    tr {
                                        td { colspan: "10", class: "empty-cell", "請點擊「讀取快取」或「線上更新排行」載入掃描資料" }
                                    }
                                } else {
                                    for (idx, r) in scanner_rows().into_iter().enumerate() {
                                        {
                                            let rank = if r.rank_pos > 0 {
                                                r.rank_pos
                                            } else {
                                                (idx + 1) as i32
                                            };
                                            rsx! {
                                                tr { key: "sc-{r.code}-{idx}",
                                                    td { class: "num mono muted", "{rank}" }
                                                    td { class: "mono bold", "{r.code}" }
                                                    td { "{r.name.trim()}" }
                                                    td { class: "num mono bold {pnl_class(r.change_price)}", "{fmt_price(r.close)}" }
                                                    td { class: "num mono {pnl_class(r.change_price)}", "{r.change_price:+.2}" }
                                                    td { class: "num mono", "{fmt_price(r.price_range)}" }
                                                    td { class: "num mono", "{fmt_int(r.total_volume)}" }
                                                    td { class: "num mono", "{fmt_yi(r.total_amount)}" }
                                                    td { class: "num mono", "{fmt_price(r.volume_ratio)}" }
                                                    td { class: "num mono bold", "{r.rank_value:.2}" }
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

            if sub_tab() == "daily_quotes" {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "全市場 2,000+ 檔盤後日行情篩選（daily_quotes）" }
                        span { class: "muted", "篩選結果：{filtered_dq.len()} 檔" }
                    }
                    div { class: "toolbar-inline",
                        div { class: "field-group",
                            label { "交易日" }
                            input {
                                class: "input",
                                r#type: "text",
                                placeholder: "最新交易日（空白）",
                                value: "{dq_date}",
                                oninput: move |e| dq_date.set(e.value()),
                            }
                        }
                        div { class: "field-group",
                            label { "最低成交額 (億)" }
                            input {
                                class: "input input-sm",
                                r#type: "text",
                                value: "{dq_min_yi}",
                                oninput: move |e| dq_min_yi.set(e.value()),
                            }
                        }
                        div { class: "field-group",
                            label { "最低振幅 (%)" }
                            input {
                                class: "input input-sm",
                                r#type: "text",
                                value: "{dq_min_amp}",
                                oninput: move |e| dq_min_amp.set(e.value()),
                            }
                        }
                        div { class: "field-group",
                            label { "代碼 / 名稱過濾" }
                            input {
                                class: "input",
                                r#type: "text",
                                placeholder: "快速過濾",
                                value: "{dq_keyword}",
                                oninput: move |e| dq_keyword.set(e.value()),
                            }
                        }
                        div { class: "chip-row",
                            for (sk, sl) in [("amount_desc", "成交額"), ("volume_desc", "成交量"), ("amplitude_desc", "振幅")] {
                                button {
                                    class: if dq_sort() == sk { "chip chip-active" } else { "chip" },
                                    onclick: move |_| dq_sort.set(sk.to_string()),
                                    "{sl}"
                                }
                            }
                            button {
                                class: "btn btn-primary",
                                disabled: loading(),
                                onclick: move |_| {
                                    let client = api_dq.clone();
                                    let d = dq_date();
                                    let min_a = dq_min_yi().parse::<f64>().ok().map(|v| v * 1e8);
                                    let min_amp = dq_min_amp().parse::<f64>().ok().filter(|v| *v > 0.0);
                                    let sb = dq_sort();
                                    spawn(async move {
                                        loading.set(true);
                                        error.set(None);
                                        match client.daily_quotes(&d, min_a, min_amp, &sb, 200).await {
                                            Ok(rows) => dq_rows.set(rows),
                                            Err(e) => error.set(Some(e)),
                                        }
                                        loading.set(false);
                                    });
                                },
                                "查詢全市場行情"
                            }
                        }
                    }

                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    th { "日期" }
                                    th { "代碼" }
                                    th { "名稱" }
                                    th { class: "num", "開盤" }
                                    th { class: "num", "最高" }
                                    th { class: "num", "最低" }
                                    th { class: "num", "收盤" }
                                    th { class: "num", "振幅" }
                                    th { class: "num", "成交量" }
                                    th { class: "num", "成交金額" }
                                }
                            }
                            tbody {
                                if filtered_dq.is_empty() {
                                    tr {
                                        td { colspan: "10", class: "empty-cell", "請先執行每日行情同步或點擊「查詢全市場行情」" }
                                    }
                                } else {
                                    for q in filtered_dq {
                                        {
                                            let delta = q.close - q.open;
                                            let amp = q.calc_amplitude_pct();
                                            rsx! {
                                                tr { key: "dq-{q.trade_date}-{q.code}",
                                                    td { class: "mono muted", "{q.trade_date}" }
                                                    td { class: "mono bold", "{q.code}" }
                                                    td { "{q.name}" }
                                                    td { class: "num mono", "{fmt_price(q.open)}" }
                                                    td { class: "num mono", "{fmt_price(q.high)}" }
                                                    td { class: "num mono", "{fmt_price(q.low)}" }
                                                    td { class: "num mono bold {pnl_class(delta)}", "{fmt_price(q.close)}" }
                                                    td { class: "num mono", "{fmt_pct(amp, false)}" }
                                                    td { class: "num mono", "{fmt_int(q.volume)}" }
                                                    td { class: "num mono", "{fmt_yi(q.amount)}" }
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
