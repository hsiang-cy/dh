//! Comprehensive HTTP router, `DuckDB` 2.0.1 analytics, and static safety integration tests
//! for the pure-Rust Dahow Tauri backend.

use std::fs;
use std::path::Path;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use dahow_tauri_lib::analytics::SQL_PRESETS;
use dahow_tauri_lib::server::{build_router, AppState};
use dahow_tauri_lib::storage::{
    ContractCatalogRow, ContractRow, CreditEnquireRow, DailyQuoteRow, IndexComponentRow,
    IndexIndustryGroupRow, KBarRow, MarketSnapshotRow, NoticeRow, PositionDetailRow, PositionRow,
    ProfitLossDetailRow, ProfitLossRow, ProfitLossSummaryRow, PunishRow, ScannerSnapshotRow,
    SettlementRow, ShortStockSourceRow, TradingLimitsRow,
};

const TEST_TOKEN: &str = "test-secret-dahow-token-123";

#[allow(clippy::too_many_lines)]
fn setup_seeded_state() -> (tempfile::TempDir, AppState) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("dahow.db");
    let state = AppState::new(db_path, TEST_TOKEN.to_string()).expect("AppState::new");
    let s = &state.storage;

    s.upsert_contracts(&[
        ContractRow {
            code: "2330".to_string(),
            name: "台積電".to_string(),
            exchange: "TSE".to_string(),
            category: "24".to_string(),
            reference: Some(1000.0),
        },
        ContractRow {
            code: "0050".to_string(),
            name: "元大台灣50".to_string(),
            exchange: "TSE".to_string(),
            category: "00".to_string(),
            reference: Some(190.0),
        },
    ])
    .expect("upsert_contracts");

    s.upsert_contract_catalog(&[ContractCatalogRow {
        region: "TW".to_string(),
        security_type: "STK".to_string(),
        code: "2330".to_string(),
        exchange: "TSE".to_string(),
        name: "台積電".to_string(),
        category: "24".to_string(),
        currency: "TWD".to_string(),
        reference: Some(1000.0),
        limit_up: Some(1100.0),
        limit_down: Some(900.0),
        day_trade: "Yes".to_string(),
        margin_loan_ratio: Some(60.0),
        short_margin_ratio: Some(90.0),
        margin_shortable: 1,
        sbl_shortable: 1,
        disposition_level: 0,
        attention_flag: 0,
        etf_constituent: 1,
        trading_suspended: 0,
        industry_l1: "半導體業".to_string(),
        industry_l2: "晶圓代工".to_string(),
        fund_category: String::new(),
        fund_sponsor: String::new(),
        expense_ratio: None,
        dividend_frequency: "季配".to_string(),
        update_date: "2025-05-01".to_string(),
    }])
    .expect("upsert_contract_catalog");

    let refs = s
        .upsert_profit_loss_batch(&[
            ProfitLossRow {
                dedup_key: "2025-03-10|2330|A001|S001|Cash|1000|1050.0000|48000.00|0".to_string(),
                date: "2025-03-10".to_string(),
                code: "2330".to_string(),
                quantity: 1000,
                price: 1050.0,
                pnl: 48_000.0,
                pr_ratio: 0.048,
                cond: "Cash".to_string(),
                dseq: "A001".to_string(),
                seqno: "S001".to_string(),
            },
            ProfitLossRow {
                dedup_key: "2025-04-15|0050|A002|S002|Cash|1000|185.0000|-5000.00|0".to_string(),
                date: "2025-04-15".to_string(),
                code: "0050".to_string(),
                quantity: 1000,
                price: 185.0,
                pnl: -5_000.0,
                pr_ratio: -0.026,
                cond: "Cash".to_string(),
                dseq: "A002".to_string(),
                seqno: "S002".to_string(),
            },
        ])
        .expect("upsert_profit_loss_batch");

    s.replace_profit_loss_details(
        refs[0].0,
        &[ProfitLossDetailRow {
            buy_date: "2025-02-10".to_string(),
            code: "2330".to_string(),
            quantity: 1000,
            buy_price: 1000.0,
            cost: 1_000_000.0,
            fee: 1425.0,
            tax: 3150.0,
            ex_dividend_amt: 0.0,
            interest: 0.0,
            dseq: "B001".to_string(),
            trade_type: "Common".to_string(),
            cond: "Cash".to_string(),
        }],
    )
    .expect("replace_profit_loss_details");

    s.replace_profit_loss_summaries(
        "2025-01-01",
        "2025-05-01",
        &[ProfitLossSummaryRow {
            begin_date: "2025-01-01".to_string(),
            end_date: "2025-05-01".to_string(),
            code: "2330".to_string(),
            cond: "Cash".to_string(),
            quantity: 1000,
            entry_price: 1000.0,
            cover_price: 1050.0,
            entry_cost: 1_000_000.0,
            cover_cost: 1_050_000.0,
            buy_cost: 1_001_425.0,
            sell_cost: 1_049_425.0,
            pnl: 48_000.0,
            pnl_pct: 4.79,
        }],
    )
    .expect("replace_profit_loss_summaries");

    s.replace_positions(
        &[PositionRow {
            code: "2330".to_string(),
            cond: "Cash".to_string(),
            direction: "Buy".to_string(),
            quantity: 1500,
            avg_price: 980.0,
            last_price: 1020.0,
            pnl: 60_000.0,
            yd_quantity: 1500,
        }],
        &[
            PositionDetailRow {
                code: "2330".to_string(),
                buy_date: "2025-01-15".to_string(),
                quantity: 1000,
                cost: 970_000.0,
                market_value: 1_020_000.0,
                pnl: 50_000.0,
                fee: 1382.0,
                ex_dividends: 4500.0,
                interest: 0.0,
                dseq: "P001".to_string(),
                cond: "Cash".to_string(),
                direction: "Buy".to_string(),
            },
            PositionDetailRow {
                code: "2330".to_string(),
                buy_date: "2025-02-20".to_string(),
                quantity: 500,
                cost: 500_000.0,
                market_value: 510_000.0,
                pnl: 10_000.0,
                fee: 712.0,
                ex_dividends: 2250.0,
                interest: 0.0,
                dseq: "P002".to_string(),
                cond: "Cash".to_string(),
                direction: "Buy".to_string(),
            },
        ],
    )
    .expect("replace_positions");

    s.replace_settlements(&[
        SettlementRow {
            t_day: 0,
            date: "2025-05-01".to_string(),
            amount: 0.0,
        },
        SettlementRow {
            t_day: 1,
            date: "2025-05-02".to_string(),
            amount: -120_000.0,
        },
    ])
    .expect("replace_settlements");

    s.upsert_trading_limits(&TradingLimitsRow {
        snapshot_date: "2025-05-01".to_string(),
        trading_limit: 5_000_000,
        trading_used: 500_000,
        trading_available: 4_500_000,
        margin_limit: 2_000_000,
        margin_used: 0,
        margin_available: 2_000_000,
        short_limit: 1_000_000,
        short_used: 0,
        short_available: 1_000_000,
        updated_at: String::new(),
    })
    .expect("upsert_trading_limits");

    s.upsert_account_snapshot("2025-05-01", Some(850_000.0), 1_470_000.0, 1_530_000.0, 60_000.0, 6750.0)
        .expect("upsert_account_snapshot");
    s.set_meta_pairs(&[
        ("last_balance", "850000"),
        ("last_balance_date", "2025-05-01"),
        ("last_sync_at", "2025-05-01 13:45:00"),
    ])
    .expect("set_meta_pairs");

    s.upsert_market_snapshots(&[MarketSnapshotRow {
        region: "TW".to_string(),
        security_type: "STK".to_string(),
        code: "2330".to_string(),
        exchange: "TSE".to_string(),
        ts: 1_746_060_000_000_000_000,
        trade_date: "2025-05-01".to_string(),
        session: "Regular".to_string(),
        open: Some(1010.0),
        high: Some(1025.0),
        low: Some(1005.0),
        close: Some(1020.0),
        reference: Some(1000.0),
        change_price: Some(20.0),
        change_rate: Some(2.0),
        change_type: "Up".to_string(),
        average_price: Some(1018.0),
        volume: Some(120),
        total_volume: Some(32_000),
        amount: Some(122_400_000.0),
        total_amount: Some(32_576_000_000.0),
        yesterday_volume: Some(28_000.0),
        volume_ratio: Some(1.14),
        buy_price: Some(1019.0),
        buy_volume: Some(50.0),
        sell_price: Some(1020.0),
        sell_volume: Some(45.0),
        ext_close: None,
        ext_high: None,
        ext_low: None,
    }])
    .expect("upsert_market_snapshots");

    s.upsert_daily_quotes(&[DailyQuoteRow {
        trade_date: "2025-05-01".to_string(),
        code: "2330".to_string(),
        open: 1010.0,
        high: 1025.0,
        low: 1005.0,
        close: 1020.0,
        volume: 32_000,
        transactions: 45_000,
        amount: 32_576_000_000,
    }])
    .expect("upsert_daily_quotes");

    s.replace_scanner_snapshot(
        "AmountRank",
        "2025-05-01",
        &[ScannerSnapshotRow {
            scanner_type: "AmountRank".to_string(),
            trade_date: "2025-05-01".to_string(),
            rank_pos: 1,
            code: "2330".to_string(),
            name: "台積電".to_string(),
            ts: 1_746_060_000_000_000_000,
            open: Some(1010.0),
            high: Some(1025.0),
            low: Some(1005.0),
            close: Some(1020.0),
            price_range: Some(20.0),
            change_price: Some(20.0),
            average_price: Some(1018.0),
            total_volume: Some(32_000),
            total_amount: Some(32_576_000_000),
            yesterday_volume: Some(28_000),
            volume_ratio: Some(1.14),
            bid_volumes: Some(1200),
            ask_volumes: Some(900),
            rank_value: Some(32_576_000_000.0),
        }],
    )
    .expect("replace_scanner_snapshot");

    s.upsert_kbars(&[
        KBarRow {
            region: "TW".to_string(),
            code: "2330".to_string(),
            ts: 1_746_061_200_000_000_000,
            open: 1010.0,
            high: 1015.0,
            low: 1008.0,
            close: 1012.0,
            volume: 100,
            amount: 101_200_000.0,
            session: 0,
        },
        KBarRow {
            region: "TW".to_string(),
            code: "2330".to_string(),
            ts: 1_746_061_500_000_000_000,
            open: 1012.0,
            high: 1022.0,
            low: 1011.0,
            close: 1020.0,
            volume: 150,
            amount: 152_700_000.0,
            session: 0,
        },
    ])
    .expect("upsert_kbars");

    s.replace_regulatory_punish(&[PunishRow {
        code: "2330".to_string(),
        start_date: "2025-05-01".to_string(),
        end_date: "2099-12-31".to_string(),
        announced_date: "2025-04-30".to_string(),
        interval: "5分盤".to_string(),
        unit_limit: Some(10.0),
        total_limit: Some(30.0),
        description: "測試處置".to_string(),
    }])
    .expect("replace_regulatory_punish");

    s.replace_regulatory_notice(&[NoticeRow {
        code: "0050".to_string(),
        announced_date: "2025-05-01".to_string(),
        close: Some(190.0),
        reason: "測試注意".to_string(),
    }])
    .expect("replace_regulatory_notice");

    s.upsert_credit_enquires(&[CreditEnquireRow {
        code: "2330".to_string(),
        update_time: "2025-05-01 14:00:00".to_string(),
        system: "TSE".to_string(),
        margin_unit: 12_000,
        short_unit: 3_500,
        margin_loan_ratio: 60,
        short_margin_ratio: 90,
    }])
    .expect("upsert_credit_enquires");

    s.upsert_short_stock_sources(&[ShortStockSourceRow {
        code: "2330".to_string(),
        short_stock_source: 800,
        ts: 1_746_060_000_000_000_000,
    }])
    .expect("upsert_short_stock_sources");

    s.replace_index_components(
        "IX0001",
        &[IndexComponentRow {
            index_code: "IX0001".to_string(),
            code: "2330".to_string(),
            category: "24".to_string(),
            price: Some(1020.0),
            reference: Some(1000.0),
            price_chg: Some(20.0),
            pct_chg: Some(2.0),
            points: Some(165.5),
            reference_weight_ppm: Some(360_000),
            total_amount: Some(32_576_000_000),
            amount_share_bps: Some(1150),
            trading_status: "Normal".to_string(),
            calculated_at: "2025-05-01T13:30:00+08:00".to_string(),
        }],
        &[IndexIndustryGroupRow {
            index_code: "IX0001".to_string(),
            category: "24".to_string(),
            name: "半導體業".to_string(),
            item_count: 35,
            equal_weight_pct_chg: Some(1.4),
            weighted_pct_chg: Some(1.9),
            points: Some(180.0),
            reference_weight_ppm: Some(420_000),
            total_amount: Some(120_000_000_000),
            amount_share_bps: Some(3200),
            advance_count: 25,
            decline_count: 8,
            unchanged_count: 2,
            breadth_bps: 7140,
            calculated_at: "2025-05-01T13:30:00+08:00".to_string(),
        }],
    )
    .expect("replace_index_components");

    (dir, state)
}

async fn send_req(
    router: &axum::Router,
    method: Method,
    uri: &str,
    token_header: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token_header {
        builder = builder.header("X-Dahow-Token", tok);
    }
    let req = if let Some(b) = body {
        builder
            .header("Content-Type", "application/json")
            .body(Body::from(b.to_string()))
            .expect("build json request")
    } else {
        builder.body(Body::empty()).expect("build empty request")
    };

    let resp = router.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
async fn health_and_token_auth_work() {
    let (_dir, state) = setup_seeded_state();
    let router = build_router(state);

    // /api/health is open without token
    let (status, health) = send_req(&router, Method::GET, "/api/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["read_only"], true);
    assert!(health["duckdb_version"]
        .as_str()
        .unwrap_or("")
        .contains("2.0"));

    // Protected route rejects missing or wrong token
    let (s_unauth, _) = send_req(&router, Method::GET, "/api/meta", None, None).await;
    assert_eq!(s_unauth, StatusCode::UNAUTHORIZED);

    let (s_bad, _) = send_req(&router, Method::GET, "/api/meta", Some("wrong"), None).await;
    assert_eq!(s_bad, StatusCode::UNAUTHORIZED);

    // Header token succeeds
    let (s_hdr, meta) = send_req(&router, Method::GET, "/api/meta", Some(TEST_TOKEN), None).await;
    assert_eq!(s_hdr, StatusCode::OK);
    assert_eq!(meta["read_only"], true);
    assert_eq!(meta["profit_loss_count"], 2);

    // Query ?token= succeeds
    let (s_q, _) = send_req(
        &router,
        Method::GET,
        &format!("/api/meta?token={TEST_TOKEN}"),
        None,
        None,
    )
    .await;
    assert_eq!(s_q, StatusCode::OK);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn overview_realized_positions_and_account_endpoints() {
    let (_dir, state) = setup_seeded_state();
    let router = build_router(state);

    // Overview KPIs — MUST NOT contain win_rate anywhere!
    let (status, kpis) = send_req(
        &router,
        Method::GET,
        "/api/overview/kpis",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !kpis.to_string().to_lowercase().contains("win_rate"),
        "KPIs must never expose win_rate"
    );
    assert_eq!(kpis["trade_count"], 2);
    assert_eq!(kpis["total_pnl"], 43_000.0);
    assert_eq!(kpis["pos_count"], 1);
    assert_eq!(kpis["acc_balance"], 850_000.0);

    // Monthly, symbols, net worth
    let (s_m, monthly) = send_req(
        &router,
        Method::GET,
        "/api/overview/monthly",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_m, StatusCode::OK);
    assert_eq!(monthly.as_array().expect("monthly array").len(), 2);

    let (s_sym, symbols) = send_req(
        &router,
        Method::GET,
        "/api/overview/symbols",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_sym, StatusCode::OK);
    assert_eq!(symbols.as_array().expect("symbols array").len(), 2);

    let (s_nw, net_worth) = send_req(
        &router,
        Method::GET,
        "/api/overview/net-worth",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_nw, StatusCode::OK);
    assert_eq!(net_worth.as_array().expect("net_worth array").len(), 1);

    // Realized list + details + summary
    let (s_r, realized) = send_req(
        &router,
        Method::GET,
        "/api/realized?page=1&page_size=10",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_r, StatusCode::OK);
    assert_eq!(realized["total"], 2);
    let items = realized["items"].as_array().expect("realized items");
    let ts_item = items
        .iter()
        .find(|i| i["code"] == "2330")
        .expect("2330 realized item");
    let pl_id = ts_item["id"].as_i64().expect("pl_id");

    let (status_details, details) = send_req(
        &router,
        Method::GET,
        &format!("/api/realized/{pl_id}/details"),
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_details, StatusCode::OK);
    assert_eq!(details.as_array().expect("details").len(), 1);

    let (status_summary, summary) = send_req(
        &router,
        Method::GET,
        "/api/realized/summary",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_summary, StatusCode::OK);
    assert_eq!(summary["source"], "official");
    assert_eq!(summary["by_symbol"].as_array().expect("by_symbol").len(), 1);

    // Positions & DCA vs Lot
    let (s_p, pos) = send_req(
        &router,
        Method::GET,
        "/api/positions",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_p, StatusCode::OK);
    assert_eq!(pos["positions"].as_array().expect("positions").len(), 1);
    assert_eq!(
        pos["positions"][0]["lots"]
            .as_array()
            .expect("lots")
            .len(),
        2
    );

    let (s_dca, dca) = send_req(
        &router,
        Method::GET,
        "/api/positions/dca-vs-lot",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_dca, StatusCode::OK);
    assert_eq!(dca.as_array().expect("dca").len(), 2);

    let (s_trades, trades) = send_req(
        &router,
        Method::GET,
        "/api/symbols/2330/trades",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_trades, StatusCode::OK);
    assert_eq!(trades["code"], "2330");
    let trade_rows = trades["trades"].as_array().expect("symbol trades");
    assert!(
        trade_rows.iter().any(|row| row["side"] == "sell"),
        "expected at least one 2330 sell"
    );
    assert!(
        trade_rows.iter().any(|row| row["kind"] == "held_lot"),
        "expected still-held 2330 lots"
    );
    assert!(
        trade_rows.iter().any(|row| row["kind"] == "closed_buy"),
        "expected closed 2330 buy lots"
    );

    // Account balance, settlements, trading limits
    let (s_bal, bal) = send_req(
        &router,
        Method::GET,
        "/api/account/balance",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_bal, StatusCode::OK);
    assert_eq!(bal["acc_balance"], 850_000.0);

    let (s_set, settlements) = send_req(
        &router,
        Method::GET,
        "/api/account/settlements",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_set, StatusCode::OK);
    assert_eq!(settlements.as_array().expect("settlements").len(), 2);

    let (s_tl, limits) = send_req(
        &router,
        Method::GET,
        "/api/account/trading-limits",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_tl, StatusCode::OK);
    assert_eq!(limits["trading_limit"], 5_000_000);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn watchlists_market_contracts_kbars_risk_and_index_endpoints() {
    let (_dir, state) = setup_seeded_state();
    let router = build_router(state);

    // Watchlists CRUD
    let (s_wl, wls) = send_req(
        &router,
        Method::GET,
        "/api/watchlists",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_wl, StatusCode::OK);
    assert_eq!(wls.as_array().expect("watchlists").len(), 1);

    let (status_create, created) = send_req(
        &router,
        Method::POST,
        "/api/watchlists",
        Some(TEST_TOKEN),
        Some(json!({ "name": "AI 概念股" })),
    )
    .await;
    assert_eq!(status_create, StatusCode::CREATED);
    let new_id = created["id"].as_i64().expect("created id");

    // Duplicate watchlist -> 409
    let (s_dup, _) = send_req(
        &router,
        Method::POST,
        "/api/watchlists",
        Some(TEST_TOKEN),
        Some(json!({ "name": "AI 概念股" })),
    )
    .await;
    assert_eq!(s_dup, StatusCode::CONFLICT);

    // Add item + delete item + delete watchlist
    let (s_add, _) = send_req(
        &router,
        Method::POST,
        &format!("/api/watchlists/{new_id}/items"),
        Some(TEST_TOKEN),
        Some(json!({ "region": "US", "security_type": "STK", "code": "NVDA", "note": "AI" })),
    )
    .await;
    assert_eq!(s_add, StatusCode::CREATED);

    let (s_rm, rm_res) = send_req(
        &router,
        Method::DELETE,
        &format!("/api/watchlists/{new_id}/items/NVDA?region=US&security_type=STK"),
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_rm, StatusCode::OK);
    assert_eq!(rm_res["deleted"], true);

    let (s_del, del_res) = send_req(
        &router,
        Method::DELETE,
        &format!("/api/watchlists/{new_id}"),
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_del, StatusCode::OK);
    assert_eq!(del_res["deleted"], true);

    // Scanners & daily quotes
    let (s_sc, scanners) = send_req(
        &router,
        Method::GET,
        "/api/market/scanners?scanner_type=AmountRank&count=10",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_sc, StatusCode::OK);
    assert_eq!(scanners["items"].as_array().expect("scanner items").len(), 1);

    let (s_dq, dq) = send_req(
        &router,
        Method::GET,
        "/api/market/daily-quotes?limit=20",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_dq, StatusCode::OK);
    assert_eq!(dq["total"], 1);
    assert!(dq["breadth"].is_object());

    // Contracts search & info
    let (status_search, cs) = send_req(
        &router,
        Method::GET,
        "/api/contracts/search?q=2330",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_search, StatusCode::OK);
    assert_eq!(cs.as_array().expect("search items").len(), 1);

    let (status_info, ci) = send_req(
        &router,
        Method::GET,
        "/api/contracts/TW/2330/info",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_info, StatusCode::OK);
    assert_eq!(ci["name"], "台積電");
    assert!(ci["snapshot"].is_object());
    assert!(ci["credit"].is_object());

    // K-bars DuckDB time_bucket resampling
    let (status_kbars, kbars) = send_req(
        &router,
        Method::GET,
        "/api/market/kbars?region=TW&code=2330&interval=15m",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_kbars, StatusCode::OK);
    assert_eq!(kbars.as_array().expect("kbars").len(), 1);
    assert_eq!(kbars[0]["volume"], 250);

    // Risk radar, punish, notice, credit, index components
    let (status_radar, radar) = send_req(
        &router,
        Method::GET,
        "/api/risk/radar",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(status_radar, StatusCode::OK);
    assert_ne!(radar.as_array().expect("radar").len(), 0);

    let (s_pu, punish) = send_req(
        &router,
        Method::GET,
        "/api/risk/punish",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_pu, StatusCode::OK);
    assert_eq!(punish.as_array().expect("punish").len(), 1);

    let (s_no, notice) = send_req(
        &router,
        Method::GET,
        "/api/risk/notice",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_no, StatusCode::OK);
    assert_eq!(notice.as_array().expect("notice").len(), 1);

    let (s_cr_l, credit) = send_req(
        &router,
        Method::GET,
        "/api/risk/credit?codes=2330",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_cr_l, StatusCode::OK);
    assert_eq!(credit.as_array().expect("credit").len(), 1);

    let (s_idx, idx) = send_req(
        &router,
        Method::GET,
        "/api/market/index-components/IX0001",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_idx, StatusCode::OK);
    assert_eq!(idx["industries"].as_array().expect("industries").len(), 1);
    assert_eq!(idx["components"].as_array().expect("components").len(), 1);
}

#[tokio::test]
async fn sql_presets_and_readonly_guard_and_stream_limits() {
    let (_dir, state) = setup_seeded_state();
    let router = build_router(state);

    // Presets endpoint returns all 10 presets, 25 tables, 4 views
    let (s_p, presets_resp) = send_req(
        &router,
        Method::GET,
        "/api/sql/presets",
        Some(TEST_TOKEN),
        None,
    )
    .await;
    assert_eq!(s_p, StatusCode::OK);
    assert_eq!(presets_resp["presets"].as_array().expect("presets").len(), 10);
    assert_eq!(presets_resp["tables"].as_array().expect("tables").len(), 25);
    assert_eq!(presets_resp["views"].as_array().expect("views").len(), 4);

    // Run every single one of the 10 presets through POST /api/sql/query
    for (id, _, sql) in SQL_PRESETS {
        let (s_q, res) = send_req(
            &router,
            Method::POST,
            "/api/sql/query",
            Some(TEST_TOKEN),
            Some(json!({ "sql": sql, "limit": 50 })),
        )
        .await;
        assert_eq!(s_q, StatusCode::OK, "preset {id} failed: {res}");
        assert!(res["columns"].is_array());
        assert!(res["rows"].is_array());
    }

    // Readonly SQL guard rejects write/DDL/multi-statement queries
    for bad_sql in [
        "DROP TABLE profit_loss",
        "INSERT INTO meta VALUES ('k', 'v')",
        "UPDATE meta SET value = 'x'",
        "DELETE FROM meta",
        "ATTACH 'other.db' AS x",
        "SELECT 1; SELECT 2",
    ] {
        let (status, body) = send_req(
            &router,
            Method::POST,
            "/api/sql/query",
            Some(TEST_TOKEN),
            Some(json!({ "sql": bad_sql, "limit": 10 })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expected 400 for `{bad_sql}`, got {status}: {body}"
        );
    }

    // Stream subscriptions limit > 200 rejected with 400
    let too_many: Vec<Value> = (0..201)
        .map(|i| json!({ "code": format!("{:04}", 1000 + i), "region": "TW", "security_type": "STK" }))
        .collect();
    let (s_lim, _) = send_req(
        &router,
        Method::POST,
        "/api/stream/subscriptions",
        Some(TEST_TOKEN),
        Some(json!({
            "ticks": too_many,
            "bidasks": [],
            "odd_lots": [],
            "kbars": [],
            "index_streams": false,
            "scanner_signals": []
        })),
    )
    .await;
    assert_eq!(s_lim, StatusCode::BAD_REQUEST);

    // Cache clear requires confirm=true
    let (s_cc_no, _) = send_req(
        &router,
        Method::POST,
        "/api/cache/clear",
        Some(TEST_TOKEN),
        Some(json!({ "confirm": false })),
    )
    .await;
    assert_eq!(s_cc_no, StatusCode::BAD_REQUEST);

    let (s_cc_ok, cc_body) = send_req(
        &router,
        Method::POST,
        "/api/cache/clear",
        Some(TEST_TOKEN),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(s_cc_ok, StatusCode::OK);
    assert_eq!(cc_body["cleared"], true);
}

#[test]
fn static_safety_audit_zero_forbidden_shioaji_or_win_rate() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let forbidden_shioaji = [
        "place_order",
        "update_order",
        "update_price",
        "update_qty",
        "cancel_order",
        "place_comboorder",
        "cancel_comboorder",
        "activate_ca",
        "subscribe_trade",
        "reserve_stock",
        "reserve_earmarking",
    ];
    let forbidden_metrics = ["win_rate", "勝率"];

    let mut checked_files = 0usize;
    for entry in fs::read_dir(&src_dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        checked_files += 1;
        let content = fs::read_to_string(&path).expect("read rs file");
        let lower = content.to_lowercase();

        for bad in forbidden_shioaji {
            assert!(
                !lower.contains(bad),
                "FORBIDDEN Shioaji symbol `{bad}` found in {}",
                path.display()
            );
        }

        // Allow only the unit test assertion string in analytics.rs; enforce zero in production code.
        let prod_code = content.split("#[cfg(test)]").next().unwrap_or(&content);
        let prod_lower = prod_code.to_lowercase();
        for bad in forbidden_metrics {
            assert!(
                !prod_lower.contains(bad),
                "FORBIDDEN win-rate metric `{bad}` found in production code of {}",
                path.display()
            );
        }
    }
    assert!(checked_files >= 8, "expected at least 8 Rust source files");

    // Verify backend.rs has zero Python / uv spawning
    let backend_rs = fs::read_to_string(src_dir.join("backend.rs")).expect("read backend.rs");
    assert!(!backend_rs.contains("dahow_backend"));
    assert!(!backend_rs.contains("pyproject.toml"));
    assert!(!backend_rs.contains("PYTHONUNBUFFERED"));
}
