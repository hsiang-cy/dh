//! End-to-end integration tests for the self-contained pure-Rust backend.
//!
//! Exercises `crate::api::ApiClient` against the live in-process `axum` server backed by
//! a temporary SQLite WAL database and DuckDB 2.0.1 (`READ_ONLY` SQLite attach).

use crate::api::{
    ApiClient, StreamSubscriptionRequest, StreamTarget, TradeFilter,
};
use crate::backend::analytics::validate_readonly_sql;
use crate::backend::storage::{
    ContractCatalogRow, CreditEnquireRow, DailyQuoteRow, IndexComponentRow, IndexIndustryGroupRow,
    KBarRow, MarketSnapshotRow, NoticeRow, PositionDetailRow, PositionRow, ProfitLossDetailRow,
    ProfitLossRow, ProfitLossSummaryRow, PunishRow, ScannerSnapshotRow, SettlementRow,
    ShortStockSourceRow, Storage, TradingLimitsRow,
};
use crate::backend::EmbeddedBackendHandle;
use std::fs;
use std::path::PathBuf;

struct TempDbGuard {
    dir: PathBuf,
    db_path: PathBuf,
}

impl TempDbGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "dahow_dioxus_test_{prefix}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("dahow.db");
        Self { dir, db_path }
    }
}

impl Drop for TempDbGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn seed_full_dataset(storage: &Storage) {
    storage
        .upsert_contract_catalog(&[
            ContractCatalogRow {
                region: "TW".into(),
                security_type: "STK".into(),
                code: "2330".into(),
                exchange: "TSE".into(),
                name: "台積電".into(),
                category: "24".into(),
                currency: "TWD".into(),
                reference: Some(1050.0),
                limit_up: Some(1155.0),
                limit_down: Some(945.0),
                day_trade: "Yes".into(),
                margin_loan_ratio: Some(0.6),
                short_margin_ratio: Some(1.5),
                margin_shortable: 1,
                sbl_shortable: 1,
                disposition_level: 0,
                attention_flag: 0,
                etf_constituent: 1,
                trading_suspended: 0,
                industry_l1: "半導體業".into(),
                industry_l2: "晶圓代工".into(),
                fund_category: String::new(),
                fund_sponsor: String::new(),
                expense_ratio: None,
                dividend_frequency: "Quarterly".into(),
                update_date: "2026-12-20".into(),
            },
            ContractCatalogRow {
                region: "TW".into(),
                security_type: "STK".into(),
                code: "0050".into(),
                exchange: "TSE".into(),
                name: "元大台灣50".into(),
                category: "00".into(),
                currency: "TWD".into(),
                reference: Some(195.0),
                limit_up: Some(214.5),
                limit_down: Some(175.5),
                day_trade: "Yes".into(),
                margin_loan_ratio: Some(0.6),
                short_margin_ratio: Some(1.5),
                margin_shortable: 1,
                sbl_shortable: 1,
                disposition_level: 0,
                attention_flag: 0,
                etf_constituent: 0,
                trading_suspended: 0,
                industry_l1: "ETF".into(),
                industry_l2: "市值型".into(),
                fund_category: "指數股票型".into(),
                fund_sponsor: "元大投信".into(),
                expense_ratio: Some(0.32),
                dividend_frequency: "SemiAnnual".into(),
                update_date: "2026-12-20".into(),
            },
            ContractCatalogRow {
                region: "US".into(),
                security_type: "STK".into(),
                code: "AAPL".into(),
                exchange: "NAS".into(),
                name: "Apple Inc.".into(),
                category: "TECH".into(),
                currency: "USD".into(),
                reference: Some(245.0),
                limit_up: None,
                limit_down: None,
                day_trade: String::new(),
                margin_loan_ratio: None,
                short_margin_ratio: None,
                margin_shortable: 0,
                sbl_shortable: 0,
                disposition_level: 0,
                attention_flag: 0,
                etf_constituent: 1,
                trading_suspended: 0,
                industry_l1: "Technology".into(),
                industry_l2: "Hardware".into(),
                fund_category: String::new(),
                fund_sponsor: String::new(),
                expense_ratio: None,
                dividend_frequency: "Quarterly".into(),
                update_date: "2026-12-20".into(),
            },
        ])
        .unwrap();

    // Realized trades + paired buy details
    let pl_refs = storage
        .upsert_profit_loss_batch(&[
            ProfitLossRow {
                dedup_key: "2026-11-15|2330|A001|001|Cash|1000|1050.0000|50000.00|0".into(),
                date: "2026-11-15".into(),
                code: "2330".into(),
                quantity: 1000,
                price: 1050.0,
                pnl: 50000.0,
                pr_ratio: 0.05,
                cond: "Cash".into(),
                dseq: "A001".into(),
                seqno: "001".into(),
            },
            ProfitLossRow {
                dedup_key: "2026-12-10|0050|A002|002|Cash|2000|190.0000|-10000.00|0".into(),
                date: "2026-12-10".into(),
                code: "0050".into(),
                quantity: 2000,
                price: 190.0,
                pnl: -10000.0,
                pr_ratio: -0.0256,
                cond: "Cash".into(),
                dseq: "A002".into(),
                seqno: "002".into(),
            },
        ])
        .unwrap();

    storage
        .replace_profit_loss_details(
            pl_refs[0].0,
            &[ProfitLossDetailRow {
                buy_date: "2026-10-15".into(),
                code: "2330".into(),
                quantity: 1000,
                buy_price: 996.0,
                cost: 996000.0,
                fee: 850.0,
                tax: 3150.0,
                ex_dividend_amt: 4000.0,
                interest: 0.0,
                dseq: "B001".into(),
                trade_type: "Common".into(),
                cond: "Cash".into(),
            }],
        )
        .unwrap();

    storage
        .replace_profit_loss_details(
            pl_refs[1].0,
            &[ProfitLossDetailRow {
                buy_date: "2026-12-01".into(),
                code: "0050".into(),
                quantity: 2000,
                buy_price: 194.5,
                cost: 389000.0,
                fee: 500.0,
                tax: 500.0,
                ex_dividend_amt: 0.0,
                interest: 0.0,
                dseq: "B002".into(),
                trade_type: "Common".into(),
                cond: "Cash".into(),
            }],
        )
        .unwrap();

    storage
        .replace_profit_loss_summaries(
            "2026-10-01",
            "2026-12-31",
            &[ProfitLossSummaryRow {
                begin_date: "2026-10-01".into(),
                end_date: "2026-12-31".into(),
                code: "2330".into(),
                cond: "Cash".into(),
                quantity: 1000,
                entry_price: 996.0,
                cover_price: 1050.0,
                entry_cost: 996000.0,
                cover_cost: 1050000.0,
                buy_cost: 996000.0,
                sell_cost: 1046000.0,
                pnl: 50000.0,
                pnl_pct: 5.02,
            }],
        )
        .unwrap();

    // Positions (round lot + odd lot DCA)
    storage
        .replace_positions(
            &[PositionRow {
                code: "2330".into(),
                cond: "Cash".into(),
                direction: "Buy".into(),
                quantity: 1200,
                avg_price: 1000.0,
                last_price: 1080.0,
                pnl: 96000.0,
                yd_quantity: 1200,
            }],
            &[
                PositionDetailRow {
                    code: "2330".into(),
                    buy_date: "2026-09-05".into(),
                    quantity: 1000,
                    cost: 1000000.0,
                    market_value: 1080000.0,
                    pnl: 80000.0,
                    fee: 1425.0,
                    ex_dividends: 4000.0,
                    interest: 0.0,
                    dseq: "P001".into(),
                    cond: "Cash".into(),
                    direction: "Buy".into(),
                },
                PositionDetailRow {
                    code: "2330".into(),
                    buy_date: "2026-10-05".into(),
                    quantity: 200,
                    cost: 200000.0,
                    market_value: 216000.0,
                    pnl: 16000.0,
                    fee: 285.0,
                    ex_dividends: 800.0,
                    interest: 0.0,
                    dseq: "P002".into(),
                    cond: "Cash".into(),
                    direction: "Buy".into(),
                },
            ],
        )
        .unwrap();

    storage
        .replace_settlements(&[
            SettlementRow {
                t_day: 0,
                date: "2026-12-21".into(),
                amount: 0.0,
            },
            SettlementRow {
                t_day: 1,
                date: "2026-12-22".into(),
                amount: 50000.0,
            },
        ])
        .unwrap();

    storage
        .upsert_trading_limits(&TradingLimitsRow {
            snapshot_date: "2026-12-21".into(),
            trading_limit: 5_000_000,
            trading_used: 200_000,
            trading_available: 4_800_000,
            margin_limit: 2_000_000,
            margin_used: 0,
            margin_available: 2_000_000,
            short_limit: 1_000_000,
            short_used: 0,
            short_available: 1_000_000,
            updated_at: String::new(),
        })
        .unwrap();

    storage
        .upsert_account_snapshot(Some(250_000.0), 1_200_000.0, 1_296_000.0, 96_000.0, 4_800.0)
        .unwrap();
    storage
        .set_meta(&[
            ("last_balance", "250000".into()),
            ("last_balance_date", "2026-12-21".into()),
            ("last_usage_mb", "12.50".into()),
            ("last_usage_limit_mb", "500".into()),
            ("last_usage_connections", "1".into()),
            ("last_sync_at", "2026-12-21 14:00:00".into()),
        ])
        .unwrap();

    // Market snapshots, scanners, daily quotes, kbars
    storage
        .upsert_market_snapshots(&[MarketSnapshotRow {
            region: "TW".into(),
            security_type: "STK".into(),
            code: "2330".into(),
            exchange: "TSE".into(),
            ts: 1_797_835_200_000_000_000,
            trade_date: "2026-12-21".into(),
            session: "regular".into(),
            open: Some(1060.0),
            high: Some(1090.0),
            low: Some(1055.0),
            close: Some(1080.0),
            reference: Some(1050.0),
            change_price: Some(30.0),
            change_rate: Some(2.86),
            change_type: "Up".into(),
            average_price: Some(1075.0),
            volume: Some(120),
            total_volume: Some(25000),
            amount: Some(129_600_000.0),
            total_amount: Some(26_875_000_000.0),
            yesterday_volume: Some(21000.0),
            volume_ratio: Some(1.19),
            buy_price: Some(1075.0),
            buy_volume: Some(50.0),
            sell_price: Some(1080.0),
            sell_volume: Some(80.0),
            ext_close: None,
            ext_high: None,
            ext_low: None,
        }])
        .unwrap();

    storage
        .replace_scanner_snapshot(
            "AmountRank",
            "2026-12-21",
            &[ScannerSnapshotRow {
                scanner_type: "AmountRank".into(),
                trade_date: "2026-12-21".into(),
                rank_pos: 1,
                code: "2330".into(),
                name: "台積電".into(),
                ts: 1_797_835_200_000_000_000,
                open: Some(1060.0),
                high: Some(1090.0),
                low: Some(1055.0),
                close: Some(1080.0),
                price_range: Some(35.0),
                change_price: Some(30.0),
                average_price: Some(1075.0),
                total_volume: Some(25000),
                total_amount: Some(26_875_000_000),
                yesterday_volume: Some(21000),
                volume_ratio: Some(1.19),
                bid_volumes: Some(12000),
                ask_volumes: Some(13000),
                rank_value: Some(26_875_000_000.0),
            }],
        )
        .unwrap();

    storage
        .upsert_daily_quotes(&[
            DailyQuoteRow {
                trade_date: "2026-12-21".into(),
                code: "2330".into(),
                open: 1060.0,
                high: 1090.0,
                low: 1055.0,
                close: 1080.0,
                volume: 25000,
                transactions: 18500,
                amount: 26_875_000_000,
            },
            DailyQuoteRow {
                trade_date: "2026-12-21".into(),
                code: "0050".into(),
                open: 196.0,
                high: 199.0,
                low: 195.0,
                close: 198.0,
                volume: 15000,
                transactions: 7200,
                amount: 2_955_000_000,
            },
        ])
        .unwrap();

    // 1-minute K-bars (2 bars in same 15m bucket, 1 bar in next 15m bucket)
    let base_ns: i64 = 1_797_843_600_000_000_000; // 2026-12-21 09:00:00 UTC
    storage
        .upsert_kbars(&[
            KBarRow {
                region: "TW".into(),
                code: "2330".into(),
                ts: base_ns,
                open: 1060.0,
                high: 1068.0,
                low: 1058.0,
                close: 1065.0,
                volume: 500,
                amount: 532_500_000.0,
                session: 0,
            },
            KBarRow {
                region: "TW".into(),
                code: "2330".into(),
                ts: base_ns + 60_000_000_000,
                open: 1065.0,
                high: 1075.0,
                low: 1064.0,
                close: 1072.0,
                volume: 700,
                amount: 749_000_000.0,
                session: 0,
            },
            KBarRow {
                region: "TW".into(),
                code: "2330".into(),
                ts: base_ns + 900_000_000_000, // +15 min
                open: 1072.0,
                high: 1085.0,
                low: 1070.0,
                close: 1080.0,
                volume: 900,
                amount: 970_200_000.0,
                session: 0,
            },
        ])
        .unwrap();

    // Risk & Chips + Index Components
    storage
        .replace_regulatory_punish(&[PunishRow {
            code: "2330".into(),
            start_date: "2026-12-15".into(),
            end_date: "2099-12-31".into(), // active future end date so risk radar triggers
            announced_date: "2026-12-14".into(),
            interval: "5分鐘".into(),
            unit_limit: Some(10.0),
            total_limit: Some(30.0),
            description: "測試處置條件".into(),
        }])
        .unwrap();

    storage
        .replace_regulatory_notice(&[NoticeRow {
            code: "0050".into(),
            announced_date: "2026-12-20".into(),
            close: Some(198.0),
            reason: "成交量放大注意".into(),
        }])
        .unwrap();

    storage
        .upsert_credit_enquires(&[CreditEnquireRow {
            code: "2330".into(),
            update_time: "2026-12-21 13:30:00".into(),
            system: "TSE".into(),
            margin_unit: 12000,
            short_unit: 450,
            margin_loan_ratio: 60,
            short_margin_ratio: 150,
        }])
        .unwrap();

    storage
        .upsert_short_stock_sources(&[ShortStockSourceRow {
            code: "2330".into(),
            short_stock_source: 88,
            ts: base_ns,
        }])
        .unwrap();

    storage
        .replace_index_components(
            "IX0001",
            &[IndexComponentRow {
                index_code: "IX0001".into(),
                code: "2330".into(),
                category: "24".into(),
                price: Some(1080.0),
                reference: Some(1050.0),
                price_chg: Some(30.0),
                pct_chg: Some(2.86),
                points: Some(245.5),
                reference_weight_ppm: Some(360_000),
                total_amount: Some(26_875_000_000),
                amount_share_bps: Some(1250),
                trading_status: "Normal".into(),
                calculated_at: "2026-12-21T13:30:00+08:00".into(),
            }],
            &[IndexIndustryGroupRow {
                index_code: "IX0001".into(),
                category: "24".into(),
                name: "半導體業".into(),
                item_count: 35,
                equal_weight_pct_chg: Some(1.85),
                weighted_pct_chg: Some(2.65),
                points: Some(280.4),
                reference_weight_ppm: Some(420_000),
                total_amount: Some(120_000_000_000),
                amount_share_bps: Some(3200),
                advance_count: 28,
                decline_count: 5,
                unchanged_count: 2,
                breadth_bps: 8000,
                calculated_at: "2026-12-21T13:30:00+08:00".into(),
            }],
        )
        .unwrap();
}

#[tokio::test]
async fn e2e_apiclient_against_embedded_pure_rust_server_and_duckdb() {
    let tmp = TempDbGuard::new("e2e");
    let storage = Storage::new(tmp.db_path.clone()).expect("init sqlite");
    seed_full_dataset(&storage);

    let handle =
        EmbeddedBackendHandle::start_with_token(tmp.db_path.clone(), "test-secret-token".into())
            .expect("start embedded pure-rust backend");

    // 1. Health is exempt from token auth; protected routes enforce X-Dahow-Token
    let unauth = ApiClient::new(&handle.base_url, "");
    let health = unauth.health().await.expect("GET /api/health");
    assert_eq!(health.status, "ok");
    assert!(health.read_only);
    assert!(
        health.duckdb_version.starts_with("2."),
        "expected DuckDB 2.x, got {}",
        health.duckdb_version
    );

    let unauth_meta = unauth.meta().await;
    assert!(unauth_meta.is_err(), "GET /api/meta without token must return 401");
    assert!(
        unauth_meta.unwrap_err().contains("401"),
        "expected HTTP 401 Unauthorized"
    );

    let wrong_tok = ApiClient::new(&handle.base_url, "wrong-token");
    assert!(wrong_tok.meta().await.is_err());

    // Authenticated client
    let api = ApiClient::new(&handle.base_url, &handle.token);

    // 2. Meta + Overview KPIs (strictly NO win_rate) + Monthly + Symbols + Net Worth
    let meta = api.meta().await.expect("GET /api/meta");
    assert_eq!(meta.cache_stats.profit_loss_count, 2);
    assert_eq!(meta.cache_stats.positions_count, 1);
    assert_eq!(meta.cache_stats.daily_quotes_count, 2);
    assert_eq!(meta.cache_stats.acc_balance, Some(250_000.0));

    // Verify raw JSON of /api/overview/kpis has ZERO win_rate / 勝率
    let raw_kpi = reqwest::Client::new()
        .get(format!("{}/api/overview/kpis", handle.base_url))
        .header("X-Dahow-Token", &handle.token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!raw_kpi.to_ascii_lowercase().contains("win_rate"));
    assert!(!raw_kpi.contains("勝率"));

    let kpis = api
        .overview_kpis(&TradeFilter::default())
        .await
        .expect("overview_kpis");
    assert_eq!(kpis.trade_count, 2);
    assert_eq!(kpis.symbol_count, 2);
    assert!((kpis.total_pnl - 40_000.0).abs() < 0.01);
    assert!((kpis.gross_profit - 50_000.0).abs() < 0.01);
    assert!((kpis.gross_loss - 10_000.0).abs() < 0.01);
    assert!((kpis.profit_factor.unwrap() - 5.0).abs() < 0.01);
    assert_eq!(kpis.pos_count, 1);
    assert!((kpis.pos_total_cost - 1_200_000.0).abs() < 0.01);
    assert!((kpis.pos_market_value - 1_296_000.0).abs() < 0.01);
    assert_eq!(kpis.acc_balance, Some(250_000.0));

    let monthly = api
        .overview_monthly(&TradeFilter::default())
        .await
        .expect("overview_monthly");
    assert_eq!(monthly.len(), 2);

    let symbols = api
        .overview_symbols(&TradeFilter::default())
        .await
        .expect("overview_symbols");
    assert_eq!(symbols.len(), 2);
    assert_eq!(symbols[0].code, "2330");

    let nw = api.overview_net_worth().await.expect("overview_net_worth");
    assert_eq!(nw.len(), 1);
    assert!((nw[0].acc_balance - 250_000.0).abs() < 0.01);

    // 3. Realized list / details / summary, Positions & DCA-vs-lot, Settlements, Trading Limits, Balance
    let realized = api
        .realized_list(&TradeFilter::default(), "date_desc", 1, 50)
        .await
        .expect("realized_list");
    assert_eq!(realized.total, 2);
    assert_eq!(realized.items.len(), 2);
    let details = api
        .realized_details(&realized.items[0].id)
        .await
        .expect("realized_details");
    assert_eq!(details.len(), 1);

    let summary = api
        .realized_summary("2026-10-01", "2026-12-31")
        .await
        .expect("realized_summary");
    assert!(summary.total.is_some());
    assert_eq!(summary.by_symbol.len(), 1);
    assert_eq!(summary.by_symbol[0].code, "2330");

    let pos_resp = api.positions("").await.expect("positions");
    assert_eq!(pos_resp.positions.len(), 1);
    assert_eq!(pos_resp.positions[0].code, "2330");
    assert_eq!(pos_resp.positions[0].lots.len(), 2);
    assert!(pos_resp.positions[0].is_punish);
    assert_eq!(pos_resp.settlements.len(), 2);

    let dca = api.positions_dca_vs_lot().await.expect("positions_dca_vs_lot");
    assert_eq!(dca.len(), 2);

    let settlements = api.account_settlements().await.expect("settlements");
    assert_eq!(settlements.len(), 2);

    let limits = api
        .account_trading_limits()
        .await
        .expect("trading_limits");
    assert_eq!(limits.trading_limit, 5_000_000);
    assert_eq!(limits.trading_available, 4_800_000);

    let bal = api.account_balance().await.expect("account_balance");
    assert_eq!(bal.acc_balance, Some(250_000.0));

    // 4. Watchlists CRUD
    let wls = api.watchlists().await.expect("list watchlists");
    assert_eq!(wls.len(), 1);
    assert_eq!(wls[0].name, "核心觀察");
    assert_eq!(wls[0].items.len(), 6);

    let created_wl = api.create_watchlist("半導體焦點").await.expect("create_watchlist");
    let new_wl_id = created_wl["id"].as_i64().expect("watchlist id");
    api.add_watchlist_item(new_wl_id, "TW", "STK", "2454")
        .await
        .expect("add_watchlist_item");
    let wls2 = api.watchlists().await.expect("list watchlists 2");
    assert_eq!(wls2.len(), 2);
    assert_eq!(wls2[1].items.len(), 1);
    assert_eq!(wls2[1].items[0].code, "2454");

    api.remove_watchlist_item(new_wl_id, "2454")
        .await
        .expect("remove_watchlist_item");
    api.delete_watchlist(new_wl_id)
        .await
        .expect("delete_watchlist");
    assert_eq!(api.watchlists().await.unwrap().len(), 1);

    // 5. Scanners, Daily Quotes, Contracts Search & Info, K-Bars Resampling
    let scanners = api
        .scanners("AmountRank", "", 50, true, false)
        .await
        .expect("scanners");
    assert_eq!(scanners.len(), 1);
    assert_eq!(scanners[0].code, "2330");

    let dq = api
        .daily_quotes("", Some(1_000_000_000.0), None, "amount_desc", 50)
        .await
        .expect("daily_quotes");
    assert_eq!(dq.len(), 2);
    assert_eq!(dq[0].code, "2330");

    let found_contracts = api
        .search_contracts("2330", "TW", 20)
        .await
        .expect("search_contracts");
    assert_eq!(found_contracts.len(), 1);
    assert_eq!(found_contracts[0].name, "台積電");

    let ci = api.contract_info("TW", "2330").await.expect("contract_info");
    assert_eq!(ci.name, "台積電");
    assert!(ci.etf_constituent);
    assert_eq!(ci.display_margin_unit(), Some(12000));
    assert_eq!(ci.short_stock_source, Some(88));
    assert_eq!(ci.punish.len(), 1);

    let kbars_15m = api
        .kbars("TW", "2330", "", "", "15m")
        .await
        .expect("kbars 15m");
    assert_eq!(kbars_15m.len(), 2, "3 one-minute bars should resample into two 15m buckets");
    assert!((kbars_15m[0].open - 1060.0).abs() < 0.01);
    assert!((kbars_15m[0].high - 1075.0).abs() < 0.01);
    assert!((kbars_15m[0].close - 1072.0).abs() < 0.01);
    assert_eq!(kbars_15m[0].volume, 1200);
    assert!(kbars_15m[0].vwap.unwrap() > 1000.0);

    // 6. Risk Radar, Punish, Notice, Credit, Index Components
    let radar = api.risk_radar().await.expect("risk_radar");
    assert!(!radar.is_empty());
    let r2330 = radar.iter().find(|r| r.code == "2330").expect("2330 in radar");
    assert!(r2330.punish.contains("處置"));

    let punish = api.risk_punish(false).await.expect("risk_punish");
    assert_eq!(punish.len(), 1);
    assert!(punish[0].is_held);

    let notice = api.risk_notice(false).await.expect("risk_notice");
    assert_eq!(notice.len(), 1);
    assert!(notice[0].is_watched);

    let credit = api.risk_credit(&["2330".to_string()]).await.expect("risk_credit");
    assert_eq!(credit.len(), 1);
    assert_eq!(credit[0].margin_unit, Some(12000));
    assert_eq!(credit[0].short_stock_source, Some(88));

    let idx = api
        .index_components("IX0001", false)
        .await
        .expect("index_components");
    assert_eq!(idx.index_code, "IX0001");
    assert_eq!(idx.industries.len(), 1);
    assert_eq!(idx.components.len(), 1);
    assert_eq!(idx.top_contributors.len(), 1);

    // 7. All 10 DuckDB 2.0.1 SQL Presets + Zero Win-Rate + Read-Only SQL Guard
    let presets_resp = api.sql_presets().await.expect("sql_presets");
    assert_eq!(presets_resp.presets.len(), 10);
    assert_eq!(presets_resp.tables.len(), 25);
    assert_eq!(presets_resp.views.len(), 4);

    for preset in &presets_resp.presets {
        assert!(
            !preset.title.contains("勝率")
                && !preset.sql.to_ascii_lowercase().contains("win_rate")
                && !preset.sql.contains("勝率"),
            "preset {} must not contain win_rate / 勝率",
            preset.key
        );
        let qr = api
            .sql_query(&preset.sql, 200)
            .await
            .unwrap_or_else(|e| panic!("preset {} failed: {e}", preset.key));
        assert!(
            !qr.columns.is_empty(),
            "preset {} returned zero columns",
            preset.key
        );
    }

    // Forbidden SQL mutations must be rejected with HTTP 400
    for bad_sql in [
        "DELETE FROM profit_loss;",
        "INSERT INTO meta VALUES ('x', 'y');",
        "UPDATE positions SET quantity = 0;",
        "DROP TABLE meta;",
        "ATTACH 'evil.db' AS e;",
        "SELECT 1; DROP TABLE meta;",
        "COPY (SELECT 1) TO 'out.csv';",
        "PRAGMA version;",
    ] {
        let res = api.sql_query(bad_sql, 100).await;
        assert!(res.is_err(), "expected readonly SQL guard to reject: {bad_sql}");
    }

    // 8. Stream subscription cap (> 200 rejected) & SSE connected frame
    let over_limit = StreamSubscriptionRequest {
        ticks: (0..201)
            .map(|i| StreamTarget {
                code: format!("{:04}", 1000 + i),
                region: "TW".into(),
                security_type: "STK".into(),
            })
            .collect(),
        ..Default::default()
    };
    assert!(
        api.update_stream_subscriptions(&over_limit).await.is_err(),
        "must reject > 200 subscriptions"
    );

    let mut saw_connected = false;
    api.stream_market_events(|frame| {
        if frame.event == "connected" {
            saw_connected = true;
            return false; // stop after first frame
        }
        false
    })
    .await
    .expect("SSE /api/stream/events");
    assert!(saw_connected, "SSE stream must emit connected frame");

    // 9. Cache clear preserves watchlists while clearing cached tables
    assert!(api.clear_cache().await.expect("clear_cache"));
    let meta_after = api.meta().await.expect("meta after clear");
    assert_eq!(meta_after.cache_stats.profit_loss_count, 0);
    assert_eq!(meta_after.cache_stats.positions_count, 0);
    assert_eq!(api.watchlists().await.unwrap().len(), 1);
}

#[test]
fn missing_date_ranges_chunks_at_most_360_days() {
    let tmp = TempDbGuard::new("ranges");
    let storage = Storage::new(tmp.db_path.clone()).expect("init sqlite");

    // 750 days forced -> must split into 3 chunks of <= 360 days each
    let chunks = storage
        .missing_date_ranges("2024-01-01", "2026-01-20", true, true, 3)
        .unwrap();
    assert_eq!(chunks.len(), 3);
    assert_eq!(chunks[0].0, "2024-01-01");
    assert_eq!(chunks[2].1, "2026-01-20");

    // Record first chunk as synced -> incremental fetch skips it
    storage
        .record_sync_range(&chunks[0].0, &chunks[0].1, 5, true)
        .unwrap();
    let remaining = storage
        .missing_date_ranges("2024-01-01", "2026-01-20", true, false, 3)
        .unwrap();
    assert_eq!(remaining.len(), 2);
    assert_ne!(remaining[0].0, "2024-01-01");
}

#[test]
fn readonly_sql_validator_handles_comments_and_strings() {
    assert!(validate_readonly_sql("SELECT 'DELETE FROM x' AS safe_str;").is_ok());
    assert!(validate_readonly_sql("-- comment\nWITH t AS (SELECT 1) SELECT * FROM t").is_ok());
    assert!(validate_readonly_sql("/* block */ DELETE FROM meta").is_err());
    assert!(validate_readonly_sql("   ").is_err());
}

#[test]
fn static_safety_zero_forbidden_shioaji_trading_calls_in_backend() {
    let backend_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("backend");

    // Construct forbidden tokens dynamically so this test file itself stays clean.
    let forbidden: Vec<String> = vec![
        ["place", "_order"].concat(),
        ["update", "_order"].concat(),
        ["update", "_price"].concat(),
        ["update", "_qty"].concat(),
        ["cancel", "_order"].concat(),
        ["place", "_comboorder"].concat(),
        ["cancel", "_comboorder"].concat(),
        ["activate", "_ca"].concat(),
        ["subscribe", "_trade"].concat(),
        ["reserve", "_stock"].concat(),
        ["reserve", "_earmarking"].concat(),
    ];

    let mut scanned = 0usize;
    for entry in fs::read_dir(&backend_dir).expect("read src/backend") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        scanned += 1;
        let content = fs::read_to_string(&path).expect("read rs file");
        let lower = content.to_ascii_lowercase();
        for bad in &forbidden {
            assert!(
                !lower.contains(bad),
                "FORBIDDEN Shioaji trading/CA identifier `{bad}` found in {}",
                path.display()
            );
        }
    }
    assert!(scanned >= 6, "expected at least 6 backend .rs files, scanned {scanned}");
}
