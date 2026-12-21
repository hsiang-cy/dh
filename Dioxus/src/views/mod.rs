//! All 8 unified Dahow read-only views and shared UI components.

pub mod live_stream;
pub mod market;
pub mod overview;
pub mod positions;
pub mod realized;
pub mod risk_chips;
pub mod sql_studio;
pub mod stock_kbar;

use dioxus::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppTab {
    Overview,
    Realized,
    Positions,
    MarketWatchlist,
    StockKbar,
    RiskChips,
    LiveStream,
    SqlStudio,
}

impl AppTab {
    pub const ALL: [AppTab; 8] = [
        AppTab::Overview,
        AppTab::Realized,
        AppTab::Positions,
        AppTab::MarketWatchlist,
        AppTab::StockKbar,
        AppTab::RiskChips,
        AppTab::LiveStream,
        AppTab::SqlStudio,
    ];

    pub fn title(self) -> &'static str {
        match self {
            AppTab::Overview => "1. 總覽",
            AppTab::Realized => "2. 已實現損益",
            AppTab::Positions => "3. 持股與交割",
            AppTab::MarketWatchlist => "4. 市場掃描與自選",
            AppTab::StockKbar => "5. 個股行情與 K 線",
            AppTab::RiskChips => "6. 籌碼與風控",
            AppTab::LiveStream => "7. 即時串流",
            AppTab::SqlStudio => "8. SQL 工作台",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            AppTab::Overview => "帳戶績效 KPI、月度損益圖表與標的排行",
            AppTab::Realized => "歷史已實現損益篩選、買進配對明細、官方彙總對帳與 CSV 匯出",
            AppTab::Positions => "精確股數持股、分批買入成本與除息、T+0/T+1/T+2 交割款與盤中額度",
            AppTab::MarketWatchlist => "6 種市場掃描排行、全市場盤後日行情篩選與 SQLite 本地自選股",
            AppTab::StockKbar => "台股／美股／指數合約搜尋、快照、SVG K 線圖與逐筆 Ticks",
            AppTab::RiskChips => "處置股、注意股、資券餘額、或有券源與大盤 32 產業權重結構",
            AppTab::LiveStream => "零流量消耗 SSE 即時報價、五檔、盤中零股、即時 K 棒與訊號牆",
            AppTab::SqlStudio => "唯讀 DuckDB 2.0+ SQL 工作台（10 組分析範本、Schema 與 CSV 匯出）",
        }
    }
}

/// Shared KPI card component (strictly Taiwan red=gain, green=loss).
#[component]
pub fn KpiCard(
    label: String,
    value: String,
    #[props(default)] sub: String,
    #[props(default = "kpi-val".to_string())] value_class: String,
) -> Element {
    rsx! {
        div { class: "kpi-card",
            div { class: "kpi-label", "{label}" }
            div { class: "{value_class}", "{value}" }
            if !sub.is_empty() {
                div { class: "kpi-sub", "{sub}" }
            }
        }
    }
}

/// Shared inline status / error message banner.
#[component]
pub fn MessageBanner(
    #[props(default)] error: Option<String>,
    #[props(default)] notice: Option<String>,
) -> Element {
    rsx! {
        if let Some(err) = error {
            div { class: "banner banner-err", "{err}" }
        }
        if let Some(msg) = notice {
            div { class: "banner banner-ok", "{msg}" }
        }
    }
}
