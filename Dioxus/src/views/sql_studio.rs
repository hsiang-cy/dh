//! Tab 8: SQL 工作台 (Read-Only DuckDB 2.0+ SQL Editor, 10 Zero-Win-Rate Presets,
//! Schema Browser, Tabular Results Viewer, and UTF-8-SIG CSV Export).

use crate::api::{ApiClient, SqlPresetItem, SqlQueryResponse, SqlSchemaObject};
use crate::format::export_csv_file;
use crate::views::MessageBanner;
use dioxus::prelude::*;
use serde_json::Value;

#[component]
pub fn SqlStudioView(api: ApiClient) -> Element {
    let mut presets = use_signal(builtin_fallback_presets);
    let mut tables = use_signal(Vec::<SqlSchemaObject>::new);
    let mut views = use_signal(Vec::<SqlSchemaObject>::new);

    let mut sql_text = use_signal(|| builtin_fallback_presets()[0].sql.clone());
    let mut limit_str = use_signal(|| "500".to_string());
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<String>);
    let mut result = use_signal(|| None::<SqlQueryResponse>);

    let api_init = api.clone();
    use_effect(move || {
        let client = api_init.clone();
        spawn(async move {
            if let Ok(resp) = client.sql_presets().await {
                if !resp.presets.is_empty() {
                    presets.set(resp.presets);
                }
                tables.set(resp.tables);
                views.set(resp.views);
            }
        });
    });

    let api_run = api.clone();

    rsx! {
        div { class: "view-stack",
            // 10 Zero-Win-Rate DuckDB 2.0+ Presets
            div { class: "card",
                div { class: "card-head",
                    h3 { "內建 10 組 DuckDB 2.0+ 唯讀分析範本" }
                    span { class: "pill pill-brand", "READ_ONLY SQLite Attach" }
                }
                div { class: "preset-grid",
                    for p in presets() {
                        {
                            let sql_copy = p.sql.clone();
                            rsx! {
                                button {
                                    key: "preset-{p.key}",
                                    class: "preset-btn",
                                    onclick: move |_| sql_text.set(sql_copy.clone()),
                                    div { class: "bold", "{p.title}" }
                                    if !p.description.is_empty() {
                                        div { class: "muted small", "{p.description}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Schema hints (views & tables)
            if !views().is_empty() || !tables().is_empty() {
                div { class: "card",
                    div { class: "schema-row",
                        span { class: "bold", "TEMP Views：" }
                        for v in views() {
                            span { key: "view-{v.name}", class: "pill pill-brand mono",
                                if v.columns.is_empty() { "{v.name}" } else { "{v.name} ({v.columns.len()})" }
                            }
                        }
                    }
                    div { class: "schema-row",
                        span { class: "bold", "SQLite Tables：" }
                        for t in tables() {
                            span { key: "tbl-{t.name}", class: "pill pill-neutral mono",
                                if t.columns.is_empty() { "{t.name}" } else { "{t.name} ({t.columns.len()})" }
                            }
                        }
                    }
                }
            }

            // SQL Editor
            div { class: "card",
                div { class: "card-head",
                    h3 { "唯讀 DuckDB SQL 編輯器（封鎖 INSERT / UPDATE / DELETE / DROP）" }
                    div { class: "inline-form",
                        label { "上限列數" }
                        input {
                            class: "input input-sm",
                            r#type: "text",
                            value: "{limit_str}",
                            oninput: move |e| limit_str.set(e.value()),
                        }
                        button {
                            class: "btn btn-primary",
                            disabled: loading(),
                            onclick: move |_| {
                                let client = api_run.clone();
                                let q = sql_text();
                                let lim = limit_str().parse::<u32>().unwrap_or(500).clamp(1, 2000);
                                spawn(async move {
                                    loading.set(true);
                                    error.set(None);
                                    notice.set(None);
                                    match client.sql_query(&q, lim).await {
                                        Ok(resp) => {
                                            notice.set(Some(format!(
                                                "查詢完成：{} 列（耗時 {:.1} ms）",
                                                resp.row_count, resp.elapsed_ms
                                            )));
                                            result.set(Some(resp));
                                        }
                                        Err(e) => error.set(Some(e)),
                                    }
                                    loading.set(false);
                                });
                            },
                            if loading() { "執行中..." } else { "執行查詢" }
                        }
                        if result().is_some() {
                            button {
                                class: "btn btn-secondary",
                                onclick: move |_| {
                                    if let Some(res) = result() {
                                        spawn(async move {
                                            let headers = res.columns;
                                            let rows: Vec<Vec<String>> = res
                                                .rows
                                                .iter()
                                                .map(|r| r.iter().map(format_sql_cell).collect())
                                                .collect();
                                            match export_csv_file("sql_result", headers, rows).await {
                                                Ok(p) => notice.set(Some(format!("已匯出 SQL 結果 CSV：{}", p.display()))),
                                                Err(msg) => notice.set(Some(msg)),
                                            }
                                        });
                                    }
                                },
                                "匯出結果 CSV"
                            }
                        }
                    }
                }
                textarea {
                    class: "sql-editor mono",
                    rows: "9",
                    value: "{sql_text}",
                    oninput: move |e| sql_text.set(e.value()),
                }
            }

            MessageBanner { error: error(), notice: notice() }

            // Query results table
            if let Some(res) = result() {
                div { class: "card",
                    div { class: "card-head",
                        h3 { "查詢結果" }
                        span { class: "muted mono", "{res.row_count} 列 ｜ {res.elapsed_ms:.1} ms" }
                    }
                    div { class: "table-wrap",
                        table { class: "data-table",
                            thead {
                                tr {
                                    for col in res.columns.iter() {
                                        th { "{col}" }
                                    }
                                }
                            }
                            tbody {
                                if res.rows.is_empty() {
                                    tr {
                                        td { colspan: "{res.columns.len().max(1)}", class: "empty-cell", "查詢回傳 0 列" }
                                    }
                                } else {
                                    for (ri, row) in res.rows.iter().enumerate() {
                                        tr { key: "sr-{ri}",
                                            for (ci, cell) in row.iter().enumerate() {
                                                td { key: "sc-{ri}-{ci}", class: "mono", "{format_sql_cell(cell)}" }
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

fn format_sql_cell(v: &Value) -> String {
    match v {
        Value::Null => "—".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Offline fallback copy of the 10 zero-win-rate DuckDB 2.0+ presets from `docs/shioaji_readonly_spec.md`.
fn builtin_fallback_presets() -> Vec<SqlPresetItem> {
    vec![
        SqlPresetItem {
            key: "monthly_pnl".into(),
            title: "1. 月度已實現損益與累計走勢".into(),
            description: "依月份彙總損益、報酬率、稅費與累計損益".into(),
            sql: "SELECT\n    strftime(CAST(date AS DATE), '%Y-%m') AS 月份,\n    COUNT(*) AS 筆數,\n    SUM(quantity) AS 總股數,\n    ROUND(SUM(buy_cost), 0) AS 投入成本,\n    ROUND(SUM(sell_amount), 0) AS 賣出金額,\n    ROUND(SUM(pnl), 0) AS 已實現損益,\n    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 月報酬率百分比,\n    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計,\n    ROUND(SUM(SUM(pnl)) OVER (ORDER BY strftime(CAST(date AS DATE), '%Y-%m')), 0) AS 累計損益\nFROM v_realized_trades\nGROUP BY 1\nORDER BY 1 DESC;".into(),
        },
        SqlPresetItem {
            key: "by_symbol".into(),
            title: "2. 各標的已實現損益排行".into(),
            description: "依標的彙總損益、報酬率與平均持有天數".into(),
            sql: "SELECT\n    code AS 代碼,\n    name AS 名稱,\n    COUNT(*) AS 次數,\n    SUM(quantity) AS 總股數,\n    ROUND(SUM(buy_cost), 0) AS 投入成本,\n    ROUND(SUM(pnl), 0) AS 已實現損益,\n    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 報酬率百分比,\n    ROUND(AVG(holding_days), 1) AS 平均持有天數,\n    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計\nFROM v_realized_trades\nGROUP BY code, name\nORDER BY 已實現損益 DESC;".into(),
        },
        SqlPresetItem {
            key: "holding_buckets".into(),
            title: "3. 持有天數區間損益分布".into(),
            description: "短線／波段／長抱之報酬率與平均單筆損益".into(),
            sql: "SELECT\n    CASE\n        WHEN holding_days IS NULL THEN '未載入明細'\n        WHEN holding_days <= 7 THEN '0~7 天（短線）'\n        WHEN holding_days <= 30 THEN '8~30 天（月內）'\n        WHEN holding_days <= 90 THEN '31~90 天（季內）'\n        WHEN holding_days <= 180 THEN '91~180 天（半年）'\n        ELSE '180 天以上（長抱）'\n    END AS 持有區間,\n    COUNT(*) AS 筆數,\n    ROUND(SUM(buy_cost), 0) AS 投入成本,\n    ROUND(SUM(pnl), 0) AS 總損益,\n    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 區間報酬率百分比,\n    ROUND(AVG(pnl), 0) AS 平均單筆損益\nFROM v_realized_trades\nGROUP BY 1\nORDER BY 總損益 DESC;".into(),
        },
        SqlPresetItem {
            key: "dca_vs_lot".into(),
            title: "4. 零股／定期定額 vs 整張成本".into(),
            description: "比較目前持股零股與整張的含息報酬率".into(),
            sql: "SELECT\n    pd.code AS 代碼,\n    COALESCE(c.name, pd.code) AS 名稱,\n    CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS 買入類型,\n    COUNT(*) AS 買入次數,\n    SUM(pd.quantity) AS 總股數,\n    ROUND(SUM(pd.cost), 0) AS 總成本,\n    ROUND(SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0), 2) AS 平均成本,\n    ROUND(SUM(pd.pnl), 0) AS 未實現損益,\n    ROUND(SUM(pd.ex_dividends), 0) AS 累計除息,\n    ROUND(SUM(pd.pnl + pd.ex_dividends), 0) AS 含息損益,\n    ROUND(100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0), 2) AS 含息報酬率百分比\nFROM position_details pd\nLEFT JOIN contracts c ON c.code = pd.code\nGROUP BY 1, 2, 3\nORDER BY pd.code, 買入類型;".into(),
        },
        SqlPresetItem {
            key: "buy_calendar".into(),
            title: "5. 目前持股各月投入資金分布".into(),
            description: "檢視各月份投入金額與未實現表現".into(),
            sql: "SELECT\n    strftime(CAST(buy_date AS DATE), '%Y-%m') AS 買入月份,\n    COUNT(*) AS 買入筆數,\n    COUNT(DISTINCT code) AS 標的數,\n    ROUND(SUM(cost), 0) AS 投入金額,\n    ROUND(SUM(fee), 0) AS 手續費,\n    ROUND(SUM(pnl), 0) AS 該批未實現損益\nFROM position_details\nGROUP BY 1\nORDER BY 1 DESC;".into(),
        },
        SqlPresetItem {
            key: "portfolio_risk_radar".into(),
            title: "6. 持股與自選股監理風險雷達".into(),
            description: "交叉比對處置股、注意股與資券券源".into(),
            sql: "SELECT * FROM v_portfolio_risk_radar;".into(),
        },
        SqlPresetItem {
            key: "industry_structure".into(),
            title: "7. 加權指數 32 產業點數貢獻".into(),
            description: "IX0001 產業加權漲跌幅、貢獻點數與廣度".into(),
            sql: "SELECT\n    category AS 產業代碼,\n    name AS 產業名稱,\n    item_count AS 家數,\n    ROUND(weighted_pct_chg, 2) AS 加權漲跌幅百分比,\n    ROUND(points, 2) AS 貢獻點數,\n    ROUND(reference_weight_ppm / 10000.0, 2) AS 權重百分比,\n    ROUND(amount_share_bps / 100.0, 2) AS 成交占比百分比,\n    advance_count AS 上漲,\n    decline_count AS 下跌\nFROM index_industry_groups\nWHERE index_code = 'IX0001'\nORDER BY points DESC;".into(),
        },
        SqlPresetItem {
            key: "kbar_15m_vwap".into(),
            title: "8. 1 分 K 重採樣 15 分 K + 均價".into(),
            description: "DuckDB time_bucket 聚合 K 線".into(),
            sql: "SELECT\n    code AS 代碼,\n    strftime(\n        time_bucket(INTERVAL '15 minutes', TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))),\n        '%Y-%m-%d %H:%M'\n    ) AS 時間區間,\n    arg_min(open, ts) AS 開盤,\n    MAX(high) AS 最高,\n    MIN(low) AS 最低,\n    arg_max(close, ts) AS 收盤,\n    SUM(volume) AS 成交量,\n    ROUND(SUM(amount) / NULLIF(SUM(volume) * 1000.0, 0), 2) AS 區間均價估算\nFROM kbars\nWHERE region = 'TW'\nGROUP BY 1, 2\nORDER BY 1, 2 DESC\nLIMIT 200;".into(),
        },
        SqlPresetItem {
            key: "market_top_turnover".into(),
            title: "9. 全市場日行情高成交額排行".into(),
            description: "最新交易日前 50 大成交額與振幅".into(),
            sql: "WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)\nSELECT\n    dq.trade_date AS 日期,\n    dq.code AS 代碼,\n    COALESCE(c.name, dq.code) AS 名稱,\n    dq.open AS 開盤,\n    dq.high AS 最高,\n    dq.low AS 最低,\n    dq.close AS 收盤,\n    ROUND(100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0), 2) AS 日內振幅百分比,\n    dq.volume AS 成交量張,\n    ROUND(dq.amount / 1e8, 2) AS 成交額億\nFROM daily_quotes dq\nJOIN latest l ON l.d = dq.trade_date\nLEFT JOIN contracts c ON c.code = dq.code\nORDER BY dq.amount DESC\nLIMIT 50;".into(),
        },
        SqlPresetItem {
            key: "net_worth_history".into(),
            title: "10. 資產淨值與持股水位走勢".into(),
            description: "銀行餘額、持股市值與總資產變化".into(),
            sql: "SELECT\n    snapshot_date AS 日期,\n    ROUND(COALESCE(acc_balance, 0), 0) AS 銀行餘額,\n    ROUND(COALESCE(total_cost, 0), 0) AS 持股成本,\n    ROUND(COALESCE(total_market_value, 0), 0) AS 持股市值,\n    ROUND(COALESCE(total_unrealized_pnl, 0), 0) AS 未實現損益,\n    ROUND(COALESCE(total_ex_dividends, 0), 0) AS 累計除息,\n    ROUND(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0) AS 總資產估算,\n    ROUND(100.0 * COALESCE(total_market_value, 0) / NULLIF(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0), 1) AS 持股水位百分比\nFROM account_snapshots\nORDER BY snapshot_date DESC;".into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_ten_readonly_and_exclude_prohibited_metric() {
        let presets = builtin_fallback_presets();
        assert_eq!(presets.len(), 10);
        for p in &presets {
            let lower = p.sql.to_lowercase();
            assert!(!lower.contains("win_rate"), "preset {} leaked prohibited metric", p.key);
            assert!(!p.title.contains("勝率"));
            assert!(!p.sql.contains("勝率"));
            assert!(!lower.contains("insert "));
            assert!(!lower.contains("delete "));
            assert!(!lower.contains("drop "));
        }
    }
}
