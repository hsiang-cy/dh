//! Async background incremental sync engine & on-demand read-only refresh service.
//!
//! Coordinates `ReadOnlyShioajiClient` with local `Storage` across all read-only scopes:
//! `account`, `realized`, `summary`, `positions`, `trading_limits`, `contracts`,
//! `regulatory`/`risk`, `index`/`index_components`, `daily_quotes`, `scanners`,
//! `credit`, and `snapshots`.

use crate::backend::shioaji::{ReadOnlyShioajiClient, ShioajiError};
use crate::backend::storage::{
    ContractCatalogRow, ContractRow, CreditEnquireRow, DailyQuoteRow, IndexComponentRow,
    IndexIndustryGroupRow, KBarRow, MarketSnapshotRow, NoticeRow, PositionDetailRow, PositionRow,
    ProfitLossDetailRow, ProfitLossRow, ProfitLossSummaryRow, PunishRow, ScannerSnapshotRow,
    SettlementRow, ShortStockSourceRow, Storage, TradingLimitsRow,
};
use crate::backend::{
    is_tw_trading_limits_window, sanitize_error_message, taipei_human_now, taipei_iso_now,
    taipei_today, DEFAULT_USAGE_LIMIT_MB, USAGE_WARNING_RATIO,
};
use chrono::{DateTime, Duration, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const SNAPSHOT_BATCH_SIZE: usize = 200;
pub const INTRADAY_TICKS_DAILY_LIMIT: u32 = 10;
pub const INTRADAY_KBARS_DAILY_LIMIT: u32 = 270;
pub const DEFAULT_SYNC_LOOKBACK_DAYS: i64 = 90;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SyncRequestParams {
    #[serde(default)]
    pub begin_date: String,
    #[serde(default)]
    pub end_date: String,
    #[serde(default = "default_true")]
    pub fetch_details: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_scopes() -> Vec<String> {
    vec![
        "realized".into(),
        "positions".into(),
        "summary".into(),
        "trading_limits".into(),
        "regulatory".into(),
        "index".into(),
    ]
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SyncReport {
    pub chunks_requested: usize,
    pub chunks_skipped_cache: bool,
    pub profit_loss_synced: usize,
    pub details_fetched: usize,
    pub details_skipped_cache: usize,
    pub summaries_synced: usize,
    pub positions_synced: usize,
    pub settlements_synced: usize,
    pub trading_limits_synced: bool,
    pub punish_synced: usize,
    pub notice_synced: usize,
    pub index_components_synced: usize,
    pub daily_quotes_synced: usize,
    pub scanners_synced: usize,
    pub credit_synced: usize,
    pub snapshots_synced: usize,
    pub contracts_resolved: usize,
    pub api_calls: usize,
    pub cancelled: bool,
    pub usage_mb: Option<f64>,
    pub usage_limit_mb: Option<f64>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncSseEvent {
    pub event: String,
    pub data: Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncJobState {
    pub job_id: String,
    pub status: String,
    pub message: String,
    pub fraction: Option<f64>,
    pub started_at: String,
    pub finished_at: String,
    pub report: Option<SyncReport>,
    pub error: Option<String>,
}

struct DailyQuotaCounters {
    date: String,
    ticks_count: u32,
    kbars_count: u32,
}

#[derive(Clone)]
pub struct SyncService {
    pub storage: Storage,
    pub shioaji: Arc<ReadOnlyShioajiClient>,
    counters: Arc<Mutex<DailyQuotaCounters>>,
}

impl SyncService {
    pub fn new(storage: Storage, shioaji: Arc<ReadOnlyShioajiClient>) -> Self {
        let today = taipei_today().format("%Y-%m-%d").to_string();
        Self {
            storage,
            shioaji,
            counters: Arc::new(Mutex::new(DailyQuotaCounters {
                date: today,
                ticks_count: 0,
                kbars_count: 0,
            })),
        }
    }

    fn reset_counters_if_needed(&self) {
        let today = taipei_today().format("%Y-%m-%d").to_string();
        let mut c = self.counters.lock().unwrap_or_else(|e| e.into_inner());
        if c.date != today {
            c.date = today;
            c.ticks_count = 0;
            c.kbars_count = 0;
        }
    }

    async fn record_usage(&self) -> (f64, f64, i64) {
        let Ok(u) = self.shioaji.usage().await else {
            return (0.0, DEFAULT_USAGE_LIMIT_MB, 0);
        };
        let bytes = val_f64(u.get("bytes")).unwrap_or(0.0);
        let limit_bytes = val_f64(u.get("limit_bytes")).unwrap_or(0.0);
        let connections = val_i64(u.get("connections")).unwrap_or(0);
        let used_mb = bytes / (1024.0 * 1024.0);
        let limit_mb = if limit_bytes > 0.0 {
            limit_bytes / (1024.0 * 1024.0)
        } else {
            DEFAULT_USAGE_LIMIT_MB
        };
        let _ = self.storage.set_meta(&[
            ("last_usage_mb", format!("{used_mb:.2}")),
            ("last_usage_limit_mb", format!("{limit_mb:.0}")),
            ("last_usage_connections", connections.to_string()),
        ]);
        (used_mb, limit_mb, connections)
    }

    async fn check_quota_guard(&self) -> Result<(f64, f64), ShioajiError> {
        let (used_mb, limit_mb, _) = self.record_usage().await;
        if limit_mb > 0.0 && (used_mb / limit_mb) >= USAGE_WARNING_RATIO {
            return Err(ShioajiError::quota_guard(used_mb, limit_mb));
        }
        Ok((used_mb, limit_mb))
    }

    pub async fn get_usage_status(&self, refresh: bool) -> Value {
        if refresh && self.shioaji.is_online_capable() {
            let (used_mb, limit_mb, connections) = self.record_usage().await;
            let remaining_mb = (limit_mb - used_mb).max(0.0);
            return json!({
                "usage_mb": round2(used_mb),
                "usage_limit_mb": round2(limit_mb),
                "remaining_mb": round2(remaining_mb),
                "connections": connections,
                "quota_warning": limit_mb > 0.0 && (used_mb / limit_mb) >= USAGE_WARNING_RATIO,
                "source": "live",
            });
        }
        let meta = self.storage.get_meta().unwrap_or_default();
        let used_mb = meta
            .get("last_usage_mb")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let limit_mb = meta
            .get("last_usage_limit_mb")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(DEFAULT_USAGE_LIMIT_MB);
        let connections = meta
            .get("last_usage_connections")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let remaining_mb = (limit_mb - used_mb).max(0.0);
        json!({
            "usage_mb": round2(used_mb),
            "usage_limit_mb": round2(limit_mb),
            "remaining_mb": round2(remaining_mb),
            "connections": connections,
            "quota_warning": limit_mb > 0.0 && (used_mb / limit_mb) >= USAGE_WARNING_RATIO,
            "source": "cached",
        })
    }

    pub async fn run_incremental_sync<F>(
        &self,
        params: &SyncRequestParams,
        cancel: &AtomicBool,
        mut emit: F,
    ) -> Result<SyncReport, ShioajiError>
    where
        F: FnMut(String, Option<f64>),
    {
        let today = taipei_today();
        let eff_end = if params.end_date.trim().is_empty() {
            today.format("%Y-%m-%d").to_string()
        } else {
            params.end_date.trim().to_string()
        };
        let eff_begin = if params.begin_date.trim().is_empty() {
            (today - Duration::days(DEFAULT_SYNC_LOOKBACK_DAYS))
                .format("%Y-%m-%d")
                .to_string()
        } else {
            params.begin_date.trim().to_string()
        };
        let scope_set: HashSet<String> = params
            .scopes
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();

        let mut report = SyncReport::default();
        emit("連線至永豐金 Shioaji（純 Rust 唯讀模式）…".into(), Some(0.03));

        // Ensure shioaji.exe server is running
        let _ = self.shioaji.ensure_server_url().await?;
        let acc = self.shioaji.stock_account().await?;
        if let Some(ref a) = acc {
            let signed = a.get("signed").and_then(Value::as_bool).unwrap_or(false);
            let _ = self.storage.set_meta(&[("signed", signed.to_string())]);
        }

        let mut all_codes: HashSet<String> = HashSet::new();

        // Accounting scopes
        let want_realized = scope_set.contains("realized") || scope_set.contains("account");
        let want_summary = scope_set.contains("summary") || scope_set.contains("account");
        let want_positions = scope_set.contains("positions") || scope_set.contains("account");
        let want_limits = scope_set.contains("trading_limits") || scope_set.contains("account");

        if want_realized {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                emit("已中止同步".into(), None);
                return Ok(report);
            }
            let Some(ref a) = acc else {
                return Err(ShioajiError::unsigned_account());
            };
            if !a.get("signed").and_then(Value::as_bool).unwrap_or(false) {
                return Err(ShioajiError::unsigned_account());
            }
            self.sync_realized(
                a,
                &eff_begin,
                &eff_end,
                params.fetch_details,
                params.force,
                &mut report,
                &mut all_codes,
                cancel,
                &mut emit,
            )
            .await?;
            if report.cancelled {
                return Ok(report);
            }
        }

        if want_summary {
            if let Some(ref a) = acc {
                if a.get("signed").and_then(Value::as_bool).unwrap_or(false) {
                    emit("同步官方已實現損益彙總…".into(), Some(0.46));
                    let cnt = self.sync_pl_summary_inner(a, &eff_begin, &eff_end).await?;
                    report.summaries_synced = cnt;
                    report.api_calls += 1;
                }
            }
        }

        if want_positions {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                emit("已中止同步".into(), None);
                return Ok(report);
            }
            let Some(ref a) = acc else {
                return Err(ShioajiError::unsigned_account());
            };
            if !a.get("signed").and_then(Value::as_bool).unwrap_or(false) {
                return Err(ShioajiError::unsigned_account());
            }
            self.sync_positions_and_account(a, &mut report, &mut all_codes, cancel, &mut emit)
                .await?;
            if report.cancelled {
                return Ok(report);
            }
        }

        if want_limits {
            let (ok, msg) = self.sync_trading_limits_inner(acc.as_ref()).await;
            report.trading_limits_synced = ok;
            if ok {
                report.api_calls += 1;
            } else {
                report.warnings.push(msg);
            }
        }

        // Market / Regulatory scopes
        if scope_set.contains("regulatory") || scope_set.contains("risk") {
            emit("同步全市場處置股與注意股…".into(), Some(0.72));
            report.punish_synced = self.sync_punish_inner().await?;
            report.notice_synced = self.sync_notice_inner().await?;
            report.api_calls += 2;
        }

        if scope_set.contains("index") || scope_set.contains("index_components") {
            emit("同步加權與櫃買大盤結構…".into(), Some(0.78));
            for idx_code in ["IX0001", "IX0043"] {
                if cancel.load(Ordering::SeqCst) {
                    report.cancelled = true;
                    return Ok(report);
                }
                let (e_cnt, _) = self.sync_index_components_inner(idx_code).await?;
                report.index_components_synced += e_cnt;
                report.api_calls += 1;
            }
        }

        if scope_set.contains("daily_quotes") {
            emit("同步全市場盤後每日行情…".into(), Some(0.84));
            report.daily_quotes_synced = self.sync_daily_quotes_inner("").await?;
            report.api_calls += 1;
        }

        if scope_set.contains("scanners") {
            emit("同步排行榜快照…".into(), Some(0.88));
            for sc in ["AmountRank", "VolumeRank", "ChangePercentRank"] {
                let (_, cnt) = self.sync_scanners_inner(sc, "", 50, true).await?;
                report.scanners_synced += cnt;
                report.api_calls += 1;
            }
        }

        if scope_set.contains("credit") {
            emit("同步持股與自選股資券餘額…".into(), Some(0.91));
            let tracked = self.storage.get_tracked_tw_stock_codes().unwrap_or_default();
            if !tracked.is_empty() {
                let (c_cnt, _) = self.sync_credit_inner(&tracked).await?;
                report.credit_synced = c_cnt;
                report.api_calls += 2;
            }
        }

        if scope_set.contains("snapshots") {
            emit("同步自選股市場快照…".into(), Some(0.93));
            let mut targets = Vec::new();
            for wl in self.storage.list_watchlists().unwrap_or_default() {
                for item in self.storage.list_watchlist_items(wl.id).unwrap_or_default() {
                    targets.push((item.region, item.security_type, item.code));
                }
            }
            let snaps = self.sync_snapshots_inner(&targets).await?;
            report.snapshots_synced = snaps.len();
            report.api_calls += targets.len().div_ceil(SNAPSHOT_BATCH_SIZE);
        }

        if scope_set.contains("contracts") {
            let tracked = self.storage.get_tracked_tw_stock_codes().unwrap_or_default();
            for c in tracked {
                all_codes.insert(c);
            }
        }

        if !all_codes.is_empty() {
            emit("補齊商品名稱與主檔規格…".into(), Some(0.96));
            let code_vec: Vec<String> = all_codes.into_iter().collect();
            report.contracts_resolved = self.resolve_missing_contracts(&code_vec, cancel).await;
        }

        let (used_mb, limit_mb, _) = self.record_usage().await;
        report.usage_mb = Some(round2(used_mb));
        report.usage_limit_mb = Some(round2(limit_mb));
        let _ = self
            .storage
            .set_meta(&[("last_sync_at", taipei_human_now())]);
        emit("同步完成！".into(), Some(1.0));
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    async fn sync_realized<F>(
        &self,
        acc: &Value,
        begin_date: &str,
        end_date: &str,
        fetch_details: bool,
        force: bool,
        report: &mut SyncReport,
        all_codes: &mut HashSet<String>,
        cancel: &AtomicBool,
        emit: &mut F,
    ) -> Result<(), ShioajiError>
    where
        F: FnMut(String, Option<f64>),
    {
        let chunks = self
            .storage
            .missing_date_ranges(begin_date, end_date, fetch_details, force, 3)
            .map_err(|e| ShioajiError::new("INVALID_DATE_RANGE", e.to_string(), 400))?;
        report.chunks_requested = chunks.len();
        if chunks.is_empty() {
            report.chunks_skipped_cache = true;
            emit("歷史已實現區間皆已快取，略過重複抓取…".into(), Some(0.35));
            return Ok(());
        }

        let total_chunks = chunks.len().max(1);
        for (idx, (c_start, c_end)) in chunks.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                emit("已中止同步（已完成資料皆已寫入本地快取）".into(), None);
                return Ok(());
            }
            let base_frac = 0.08 + 0.37 * (idx as f64 / total_chunks as f64);
            emit(
                format!(
                    "同步已實現損益 ({}/{})：{c_start} ~ {c_end}…",
                    idx + 1,
                    chunks.len()
                ),
                Some(base_frac),
            );

            let raw_items = self.shioaji.profit_loss(acc, c_start, c_end).await?;
            report.api_calls += 1;

            let stock_items: Vec<&Value> = raw_items
                .iter()
                .filter(|item| item.get("dseq").is_some())
                .collect();

            let mut seen_counter: HashMap<String, usize> = HashMap::new();
            let mut batch_rows = Vec::with_capacity(stock_items.len());
            for item in &stock_items {
                let d_str = date_str(item.get("date"));
                let code = val_str(item.get("code"));
                let qty = val_i64(item.get("quantity")).unwrap_or(0);
                let price = val_f64(item.get("price")).unwrap_or(0.0);
                let pnl = val_f64(item.get("pnl")).unwrap_or(0.0);
                let pr_ratio = val_f64(item.get("pr_ratio")).unwrap_or(0.0);
                let cond = val_str(item.get("cond"));
                let dseq = val_str(item.get("dseq"));
                let seqno = val_str(item.get("seqno"));

                let sig = format!("{d_str}|{code}|{dseq}|{seqno}|{cond}|{qty}|{price:.4}|{pnl:.2}");
                let occ = *seen_counter.get(&sig).unwrap_or(&0);
                seen_counter.insert(sig.clone(), occ + 1);
                let dedup_key = format!("{sig}|{occ}");

                if !code.is_empty() {
                    all_codes.insert(code.clone());
                }
                batch_rows.push(ProfitLossRow {
                    dedup_key,
                    date: d_str,
                    code,
                    quantity: qty,
                    price,
                    pnl,
                    pr_ratio,
                    cond,
                    dseq,
                    seqno,
                });
            }

            let db_refs = self
                .storage
                .upsert_profit_loss_batch(&batch_rows)
                .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
            report.profit_loss_synced += batch_rows.len();

            if fetch_details && !stock_items.is_empty() {
                let span = 0.37 / total_chunks as f64;
                for (i, (raw_item, (pl_id, has_details))) in
                    stock_items.iter().zip(db_refs.iter()).enumerate()
                {
                    if cancel.load(Ordering::SeqCst) {
                        report.cancelled = true;
                        emit("已中止同步（已完成資料皆已寫入本地快取）".into(), None);
                        return Ok(());
                    }
                    if *has_details && !force {
                        report.details_skipped_cache += 1;
                        continue;
                    }
                    let frac = base_frac + span * ((i + 1) as f64 / stock_items.len() as f64);
                    let code = val_str(raw_item.get("code"));
                    emit(
                        format!(
                            "抓取買入明細 ({}/{})：{}/{}（{code}）…",
                            idx + 1,
                            total_chunks,
                            i + 1,
                            stock_items.len()
                        ),
                        Some(frac),
                    );
                    if let Some(detail_id) = raw_item.get("id").cloned() {
                        let raw_details = self.shioaji.profit_loss_detail(acc, detail_id).await?;
                        report.api_calls += 1;
                        let detail_rows: Vec<ProfitLossDetailRow> = raw_details
                            .iter()
                            .filter(|d| d.get("cost").is_some())
                            .map(|d| ProfitLossDetailRow {
                                buy_date: date_str(d.get("date")),
                                code: val_str(d.get("code")),
                                quantity: val_i64(d.get("quantity")).unwrap_or(0),
                                buy_price: val_f64(d.get("price")).unwrap_or(0.0),
                                cost: val_f64(d.get("cost")).unwrap_or(0.0),
                                fee: val_f64(d.get("fee")).unwrap_or(0.0),
                                tax: val_f64(d.get("tax")).unwrap_or(0.0),
                                ex_dividend_amt: val_f64(d.get("ex_dividend_amt")).unwrap_or(0.0),
                                interest: val_f64(d.get("interest")).unwrap_or(0.0),
                                dseq: val_str(d.get("dseq")),
                                trade_type: val_str(d.get("trade_type")),
                                cond: val_str(d.get("cond")),
                            })
                            .collect();
                        let _ = self.storage.replace_profit_loss_details(*pl_id, &detail_rows);
                        report.details_fetched += 1;
                    }
                }
            }

            let _ = self
                .storage
                .record_sync_range(c_start, c_end, batch_rows.len() as i64, fetch_details);
        }
        Ok(())
    }

    async fn sync_pl_summary_inner(
        &self,
        acc: &Value,
        begin_date: &str,
        end_date: &str,
    ) -> Result<usize, ShioajiError> {
        let res = self
            .shioaji
            .profit_loss_summary(acc, begin_date, end_date)
            .await?;
        let arr = res
            .get("profitloss_sum")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let rows: Vec<ProfitLossSummaryRow> = arr
            .iter()
            .map(|item| {
                let pnl_pct = val_f64(item.get("pnl_pct"))
                    .or_else(|| val_f64(item.get("pr_ratio")))
                    .unwrap_or(0.0);
                let cond_raw = val_str(item.get("cond"));
                ProfitLossSummaryRow {
                    begin_date: begin_date.to_string(),
                    end_date: end_date.to_string(),
                    code: val_str(item.get("code")),
                    cond: if cond_raw.is_empty() {
                        "Cash".to_string()
                    } else {
                        cond_raw
                    },
                    quantity: val_i64(item.get("quantity")).unwrap_or(0),
                    entry_price: val_f64(item.get("entry_price")).unwrap_or(0.0),
                    cover_price: val_f64(item.get("cover_price")).unwrap_or(0.0),
                    entry_cost: val_f64(item.get("entry_cost")).unwrap_or(0.0),
                    cover_cost: val_f64(item.get("cover_cost")).unwrap_or(0.0),
                    buy_cost: val_f64(item.get("buy_cost")).unwrap_or(0.0),
                    sell_cost: val_f64(item.get("sell_cost")).unwrap_or(0.0),
                    pnl: val_f64(item.get("pnl")).unwrap_or(0.0),
                    pnl_pct,
                }
            })
            .collect();
        let cnt = rows.len();
        self.storage
            .replace_profit_loss_summaries(begin_date, end_date, &rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(cnt)
    }

    async fn sync_positions_and_account<F>(
        &self,
        acc: &Value,
        report: &mut SyncReport,
        all_codes: &mut HashSet<String>,
        cancel: &AtomicBool,
        emit: &mut F,
    ) -> Result<(), ShioajiError>
    where
        F: FnMut(String, Option<f64>),
    {
        emit("同步目前持股與逐筆買入明細…".into(), Some(0.50));
        let raw_positions = self.shioaji.positions(acc).await?;
        report.api_calls += 1;

        let stock_positions: Vec<&Value> = raw_positions
            .iter()
            .filter(|p| p.get("yd_quantity").is_some())
            .collect();

        let mut pos_rows = Vec::with_capacity(stock_positions.len());
        let mut pos_detail_rows = Vec::new();

        for (i, pos) in stock_positions.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                emit("已中止同步".into(), None);
                return Ok(());
            }
            let code = val_str(pos.get("code"));
            if !code.is_empty() {
                all_codes.insert(code.clone());
            }
            pos_rows.push(PositionRow {
                code: code.clone(),
                cond: val_str(pos.get("cond")),
                direction: val_str(pos.get("direction")),
                quantity: val_i64(pos.get("quantity")).unwrap_or(0),
                avg_price: val_f64(pos.get("price")).unwrap_or(0.0),
                last_price: val_f64(pos.get("last_price")).unwrap_or(0.0),
                pnl: val_f64(pos.get("pnl")).unwrap_or(0.0),
                yd_quantity: val_i64(pos.get("yd_quantity")).unwrap_or(0),
            });

            emit(
                format!(
                    "更新持股買入明細 ({}/{})：{code}…",
                    i + 1,
                    stock_positions.len()
                ),
                Some(0.52 + 0.10 * ((i + 1) as f64 / stock_positions.len().max(1) as f64)),
            );

            if let Some(pid) = val_i64(pos.get("id")) {
                let raw_pd = self.shioaji.position_detail(acc, pid).await?;
                report.api_calls += 1;
                for d in raw_pd.iter().filter(|d| d.get("ex_dividends").is_some()) {
                    pos_detail_rows.push(PositionDetailRow {
                        code: val_str(d.get("code")),
                        buy_date: date_str(d.get("date")),
                        quantity: val_i64(d.get("quantity")).unwrap_or(0),
                        // Shioaji StockPositionDetail.price = total cost, last_price = total market value
                        cost: val_f64(d.get("price")).unwrap_or(0.0),
                        market_value: val_f64(d.get("last_price")).unwrap_or(0.0),
                        pnl: val_f64(d.get("pnl")).unwrap_or(0.0),
                        fee: val_f64(d.get("fee")).unwrap_or(0.0),
                        ex_dividends: val_f64(d.get("ex_dividends")).unwrap_or(0.0),
                        interest: val_f64(d.get("interest")).unwrap_or(0.0),
                        dseq: val_str(d.get("dseq")),
                        cond: val_str(d.get("cond")),
                        direction: val_str(d.get("direction")),
                    });
                }
            }
        }

        self.storage
            .replace_positions(&pos_rows, &pos_detail_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        report.positions_synced = pos_rows.len();

        emit("同步交割款與銀行帳戶餘額…".into(), Some(0.64));
        let raw_settlements = self.shioaji.settlements(acc).await?;
        report.api_calls += 1;
        let settlement_rows: Vec<SettlementRow> = raw_settlements
            .iter()
            .filter(|s| s.get("T").is_some())
            .map(|s| SettlementRow {
                t_day: val_i64(s.get("T")).unwrap_or(0) as i32,
                date: date_str(s.get("date")),
                amount: val_f64(s.get("amount")).unwrap_or(0.0),
            })
            .collect();
        let _ = self.storage.replace_settlements(&settlement_rows);
        report.settlements_synced = settlement_rows.len();

        let mut acc_balance = None;
        let mut bal_date = String::new();
        match self.shioaji.account_balance(Some(acc)).await {
            Ok(bal) => {
                report.api_calls += 1;
                if let Some(b) = val_f64(bal.get("acc_balance")) {
                    acc_balance = Some(b);
                    bal_date = val_str(bal.get("date"));
                }
            }
            Err(e) => {
                report
                    .warnings
                    .push(format!("銀行餘額查詢略過：{}", sanitize_error_message(&e.message)));
            }
        }

        let total_cost: f64 = pos_detail_rows.iter().map(|d| d.cost).sum();
        let total_mv: f64 = pos_detail_rows.iter().map(|d| d.market_value).sum();
        let total_pnl: f64 = pos_rows.iter().map(|p| p.pnl).sum();
        let total_ex_div: f64 = pos_detail_rows.iter().map(|d| d.ex_dividends).sum();
        let _ = self.storage.upsert_account_snapshot(
            acc_balance,
            total_cost,
            total_mv,
            total_pnl,
            total_ex_div,
        );
        if let Some(b) = acc_balance {
            let _ = self.storage.set_meta(&[
                ("last_balance", format!("{b:.0}")),
                ("last_balance_date", bal_date),
            ]);
        }
        Ok(())
    }

    async fn sync_trading_limits_inner(&self, acc: Option<&Value>) -> (bool, String) {
        if !is_tw_trading_limits_window() {
            return (
                false,
                "僅於交易日 08:30-15:00 提供即時交易額度，已保留上次快取值。".to_string(),
            );
        }
        let Some(a) = acc else {
            return (false, "無有效已簽署證券帳號，略過交易額度查詢。".to_string());
        };
        if !a.get("signed").and_then(Value::as_bool).unwrap_or(false) {
            return (false, "無有效已簽署證券帳號，略過交易額度查詢。".to_string());
        }
        match self.shioaji.trading_limits(a).await {
            Ok(tl) => {
                let row = TradingLimitsRow {
                    snapshot_date: taipei_today().format("%Y-%m-%d").to_string(),
                    trading_limit: val_i64(tl.get("trading_limit")).unwrap_or(0),
                    trading_used: val_i64(tl.get("trading_used")).unwrap_or(0),
                    trading_available: val_i64(tl.get("trading_available")).unwrap_or(0),
                    margin_limit: val_i64(tl.get("margin_limit")).unwrap_or(0),
                    margin_used: val_i64(tl.get("margin_used")).unwrap_or(0),
                    margin_available: val_i64(tl.get("margin_available")).unwrap_or(0),
                    short_limit: val_i64(tl.get("short_limit")).unwrap_or(0),
                    short_used: val_i64(tl.get("short_used")).unwrap_or(0),
                    short_available: val_i64(tl.get("short_available")).unwrap_or(0),
                    updated_at: taipei_iso_now(),
                };
                let _ = self.storage.upsert_trading_limits(&row);
                (true, "已更新當日交易額度。".to_string())
            }
            Err(e) => (
                false,
                format!("交易額度暫時無法查詢（顯示快取）：{}", e.message),
            ),
        }
    }

    async fn sync_punish_inner(&self) -> Result<usize, ShioajiError> {
        let v = self.shioaji.regulatory_punish().await?;
        let codes = arr_field(&v, "code");
        let starts = arr_field(&v, "start_date");
        let ends = arr_field(&v, "end_date");
        let announced = arr_field(&v, "announced_date");
        let intervals = arr_field(&v, "interval");
        let unit_limits = arr_field(&v, "unit_limit");
        let total_limits = arr_field(&v, "total_limit");
        let descriptions = arr_field(&v, "description");

        let rows: Vec<PunishRow> = codes
            .iter()
            .enumerate()
            .map(|(i, code)| PunishRow {
                code: val_str(Some(code)).to_uppercase(),
                start_date: date_str(starts.get(i)),
                end_date: date_str(ends.get(i)),
                announced_date: date_str(announced.get(i)),
                interval: val_str(intervals.get(i)),
                unit_limit: val_f64(unit_limits.get(i)),
                total_limit: val_f64(total_limits.get(i)),
                description: val_str(descriptions.get(i)),
            })
            .collect();
        let cnt = rows.len();
        self.storage
            .replace_regulatory_punish(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(cnt)
    }

    async fn sync_notice_inner(&self) -> Result<usize, ShioajiError> {
        let v = self.shioaji.regulatory_notice().await?;
        let codes = arr_field(&v, "code");
        let announced = arr_field(&v, "announced_date");
        let closes = arr_field(&v, "close");
        let reasons = arr_field(&v, "reason");

        let rows: Vec<NoticeRow> = codes
            .iter()
            .enumerate()
            .map(|(i, code)| NoticeRow {
                code: val_str(Some(code)).to_uppercase(),
                announced_date: date_str(announced.get(i)),
                close: val_f64(closes.get(i)),
                reason: val_str(reasons.get(i)),
            })
            .collect();
        let cnt = rows.len();
        self.storage
            .replace_regulatory_notice(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(cnt)
    }

    async fn sync_index_components_inner(&self, index_code: &str) -> Result<(usize, usize), ShioajiError> {
        let norm_idx = index_code.trim().to_uppercase();
        let Some(contract) = self.shioaji.get_contract(&norm_idx, "TW", "IND").await? else {
            return Ok((0, 0));
        };
        let res = self.shioaji.index_components(&contract).await?;
        let calc_at = {
            let s = val_str(res.get("calculated_at"));
            if s.is_empty() {
                taipei_iso_now()
            } else {
                s
            }
        };

        let mut entries = Vec::new();
        for entry in arr_field(&res, "entries") {
            let e_code = entry
                .get("contract")
                .and_then(|c| c.get("code"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_uppercase();
            if e_code.is_empty() {
                continue;
            }
            entries.push(IndexComponentRow {
                index_code: norm_idx.clone(),
                code: e_code,
                category: val_str(entry.get("category")),
                price: val_f64(entry.get("price")),
                reference: val_f64(entry.get("reference")),
                price_chg: val_f64(entry.get("price_chg")),
                pct_chg: val_f64(entry.get("pct_chg")),
                points: val_f64(entry.get("points")),
                reference_weight_ppm: val_i64(entry.get("reference_weight_ppm")),
                total_amount: val_i64(entry.get("total_amount")),
                amount_share_bps: val_i64(entry.get("amount_share_bps")),
                trading_status: val_str(entry.get("trading_status")),
                calculated_at: calc_at.clone(),
            });
        }

        let mut groups = Vec::new();
        for grp in arr_field(&res, "groups") {
            groups.push(IndexIndustryGroupRow {
                index_code: norm_idx.clone(),
                category: val_str(grp.get("category")),
                name: val_str(grp.get("name")),
                item_count: val_i64(grp.get("item_count")).unwrap_or(0),
                equal_weight_pct_chg: val_f64(grp.get("equal_weight_pct_chg")),
                weighted_pct_chg: val_f64(grp.get("weighted_pct_chg")),
                points: val_f64(grp.get("points")),
                reference_weight_ppm: val_i64(grp.get("reference_weight_ppm")),
                total_amount: val_i64(grp.get("total_amount")),
                amount_share_bps: val_i64(grp.get("amount_share_bps")),
                advance_count: val_i64(grp.get("advance_count")).unwrap_or(0),
                decline_count: val_i64(grp.get("decline_count")).unwrap_or(0),
                unchanged_count: val_i64(grp.get("unchanged_count")).unwrap_or(0),
                breadth_bps: val_i64(grp.get("breadth_bps")).unwrap_or(0),
                calculated_at: calc_at.clone(),
            });
        }

        let e_len = entries.len();
        let g_len = groups.len();
        self.storage
            .replace_index_components(&norm_idx, &entries, &groups)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok((e_len, g_len))
    }

    async fn sync_daily_quotes_inner(&self, target_date: &str) -> Result<usize, ShioajiError> {
        self.check_quota_guard().await?;
        let d_str = if target_date.trim().is_empty() {
            taipei_today().format("%Y-%m-%d").to_string()
        } else {
            target_date.trim()[..target_date.trim().len().min(10)].to_string()
        };
        let dq = self.shioaji.daily_quotes(&d_str).await?;
        let dates = arr_field(&dq, "Date");
        let codes = arr_field(&dq, "Code");
        let opens = arr_field(&dq, "Open");
        let highs = arr_field(&dq, "High");
        let lows = arr_field(&dq, "Low");
        let closes = arr_field(&dq, "Close");
        let volumes = arr_field(&dq, "Volume");
        let txns = arr_field(&dq, "Transaction");
        let amounts = arr_field(&dq, "Amount");

        let rows: Vec<DailyQuoteRow> = codes
            .iter()
            .enumerate()
            .map(|(i, code)| DailyQuoteRow {
                trade_date: {
                    let s = date_str(dates.get(i));
                    if s.is_empty() {
                        d_str.clone()
                    } else {
                        s
                    }
                },
                code: val_str(Some(code)).to_uppercase(),
                open: val_f64(opens.get(i)).unwrap_or(0.0),
                high: val_f64(highs.get(i)).unwrap_or(0.0),
                low: val_f64(lows.get(i)).unwrap_or(0.0),
                close: val_f64(closes.get(i)).unwrap_or(0.0),
                volume: val_i64(volumes.get(i)).unwrap_or(0),
                transactions: val_i64(txns.get(i)).unwrap_or(0),
                amount: val_i64(amounts.get(i)).unwrap_or(0),
            })
            .collect();
        let cnt = rows.len();
        self.storage
            .upsert_daily_quotes(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(cnt)
    }

    async fn sync_scanners_inner(
        &self,
        scanner_type: &str,
        date: &str,
        count: u32,
        descending: bool,
    ) -> Result<(String, usize), ShioajiError> {
        let mut trade_date = if date.trim().is_empty() {
            taipei_today().format("%Y-%m-%d").to_string()
        } else {
            date.trim().to_string()
        };
        let items = self
            .shioaji
            .scanner(scanner_type, &trade_date, descending, count)
            .await?;
        let mut rows = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let item_date = {
                let d = date_str(item.get("date"));
                if d.is_empty() {
                    trade_date.clone()
                } else {
                    trade_date = d.clone();
                    d
                }
            };
            rows.push(ScannerSnapshotRow {
                scanner_type: scanner_type.to_string(),
                trade_date: item_date,
                rank_pos: (idx + 1) as i64,
                code: val_str(item.get("code")).to_uppercase(),
                name: val_str(item.get("name")),
                ts: val_ts_ns(item.get("ts").or_else(|| item.get("datetime"))),
                open: val_f64(item.get("open")),
                high: val_f64(item.get("high")),
                low: val_f64(item.get("low")),
                close: val_f64(item.get("close")),
                price_range: val_f64(item.get("price_range")),
                change_price: val_f64(item.get("change_price")),
                average_price: val_f64(item.get("average_price")),
                total_volume: val_i64(item.get("total_volume")),
                total_amount: val_i64(item.get("total_amount")),
                yesterday_volume: val_i64(item.get("yesterday_volume")),
                volume_ratio: val_f64(item.get("volume_ratio")),
                bid_volumes: val_i64(item.get("bid_volumes")),
                ask_volumes: val_i64(item.get("ask_volumes")),
                rank_value: val_f64(item.get("rank_value")),
            });
        }
        let cnt = rows.len();
        self.storage
            .replace_scanner_snapshot(scanner_type, &trade_date, &rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok((trade_date, cnt))
    }

    async fn sync_credit_inner(&self, codes: &[String]) -> Result<(usize, usize), ShioajiError> {
        let mut clean: Vec<String> = codes
            .iter()
            .map(|c| c.trim().to_uppercase())
            .filter(|c| !c.is_empty())
            .collect();
        clean.sort();
        clean.dedup();
        if clean.is_empty() {
            return Ok((0, 0));
        }

        let mut contracts = Vec::new();
        for code in &clean {
            if let Ok(Some(c)) = self.shioaji.get_contract(code, "TW", "STK").await {
                contracts.push(c);
            }
        }
        if contracts.is_empty() {
            return Ok((0, 0));
        }

        let raw_credits = self.shioaji.credit_enquire(&contracts).await?;
        let credit_rows: Vec<CreditEnquireRow> = raw_credits
            .iter()
            .filter_map(|c| {
                let code = val_str(c.get("stock_id")).to_uppercase();
                if code.is_empty() {
                    return None;
                }
                Some(CreditEnquireRow {
                    code,
                    update_time: val_str(c.get("update_time")),
                    system: val_str(c.get("system")),
                    margin_unit: val_i64(c.get("margin_unit")).unwrap_or(0),
                    short_unit: val_i64(c.get("short_unit")).unwrap_or(0),
                    margin_loan_ratio: val_i64(c.get("margin_loan_ratio")).unwrap_or(0),
                    short_margin_ratio: val_i64(c.get("short_margin_ratio")).unwrap_or(0),
                })
            })
            .collect();
        let _ = self.storage.upsert_credit_enquires(&credit_rows);

        let raw_shorts = self.shioaji.short_stock_sources(&contracts).await?;
        let short_rows: Vec<ShortStockSourceRow> = raw_shorts
            .iter()
            .filter_map(|s| {
                let code = val_str(s.get("code")).to_uppercase();
                if code.is_empty() {
                    return None;
                }
                Some(ShortStockSourceRow {
                    code,
                    short_stock_source: val_i64(s.get("short_stock_source")).unwrap_or(0),
                    ts: val_ts_ns(s.get("ts").or_else(|| s.get("datetime"))),
                })
            })
            .collect();
        let _ = self.storage.upsert_short_stock_sources(&short_rows);
        Ok((credit_rows.len(), short_rows.len()))
    }

    async fn sync_snapshots_inner(
        &self,
        targets: &[(String, String, String)],
    ) -> Result<Vec<MarketSnapshotRow>, ShioajiError> {
        let mut resolved = Vec::new();
        for (region, sec_type, code) in targets {
            let reg_u = region.trim().to_uppercase();
            let sec_u = sec_type.trim().to_uppercase();
            let code_u = code.trim().to_uppercase();
            if let Ok(Some(c)) = self.shioaji.get_contract(&code_u, &reg_u, &sec_u).await {
                resolved.push((reg_u, sec_u, c));
            }
        }

        let mut all_rows = Vec::new();
        for chunk in resolved.chunks(SNAPSHOT_BATCH_SIZE) {
            let req_contracts: Vec<Value> = chunk.iter().map(|(_, _, c)| c.clone()).collect();
            let snaps = self.shioaji.snapshots(&req_contracts).await?;
            let meta_map: HashMap<String, (String, String)> = chunk
                .iter()
                .filter_map(|(r, s, c)| {
                    c.get("code")
                        .and_then(Value::as_str)
                        .map(|code| (code.to_uppercase(), (r.clone(), s.clone())))
                })
                .collect();
            for snap in snaps {
                let code = val_str(snap.get("code")).to_uppercase();
                let (reg_u, sec_u) = meta_map
                    .get(&code)
                    .cloned()
                    .unwrap_or_else(|| ("TW".to_string(), "STK".to_string()));
                all_rows.push(snapshot_val_to_row(&reg_u, &sec_u, &snap));
            }
        }
        let _ = self.storage.upsert_market_snapshots(&all_rows);
        Ok(all_rows)
    }

    async fn resolve_missing_contracts(&self, codes: &[String], cancel: &AtomicBool) -> usize {
        let missing = self
            .storage
            .get_missing_contract_codes(codes)
            .unwrap_or_default();
        if missing.is_empty() {
            return 0;
        }
        let mut catalog_rows = Vec::new();
        let mut legacy_rows = Vec::new();
        for code in missing {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(Some(info)) = self.shioaji.get_contract_info(&code, "TW", "STK").await {
                let cat = contract_info_val_to_catalog_row("TW", "STK", &code, &info);
                legacy_rows.push(ContractRow {
                    code: code.clone(),
                    name: if cat.name.is_empty() {
                        code.clone()
                    } else {
                        cat.name.clone()
                    },
                    exchange: cat.exchange.clone(),
                    category: cat.category.clone(),
                    reference: cat.reference,
                });
                catalog_rows.push(cat);
            }
        }
        if !catalog_rows.is_empty() {
            let _ = self.storage.upsert_contract_catalog(&catalog_rows);
            return catalog_rows.len();
        }
        if !legacy_rows.is_empty() {
            let _ = self.storage.upsert_contracts(&legacy_rows);
            return legacy_rows.len();
        }
        0
    }

    // ---------------- Public On-Demand Refresh Endpoints ----------------
    pub async fn refresh_trading_limits(&self) -> Value {
        let in_window = is_tw_trading_limits_window();
        let (stale, message) = if in_window && self.shioaji.is_online_capable() {
            match self.shioaji.stock_account().await {
                Ok(acc) => {
                    let (ok, msg) = self.sync_trading_limits_inner(acc.as_ref()).await;
                    let _ = self.record_usage().await;
                    (!ok, msg)
                }
                Err(e) => (true, e.message),
            }
        } else if !in_window {
            (
                true,
                "交易額度僅於台股交易日 08:30-15:00 提供即時查詢，目前顯示最近一次快取。"
                    .to_string(),
            )
        } else {
            (true, "目前為離線模式，顯示最近一次快取。".to_string())
        };

        let today = taipei_today().format("%Y-%m-%d").to_string();
        match self.storage.get_latest_trading_limits().ok().flatten() {
            Some(row) => json!({
                "snapshot_date": row.snapshot_date,
                "trading_limit": row.trading_limit,
                "trading_used": row.trading_used,
                "trading_available": row.trading_available,
                "margin_limit": row.margin_limit,
                "margin_used": row.margin_used,
                "margin_available": row.margin_available,
                "short_limit": row.short_limit,
                "short_used": row.short_used,
                "short_available": row.short_available,
                "updated_at": row.updated_at,
                "stale": stale || row.snapshot_date != today,
                "within_trading_hours": in_window,
                "message": message,
            }),
            None => json!({
                "snapshot_date": "",
                "trading_limit": 0,
                "trading_used": 0,
                "trading_available": 0,
                "margin_limit": 0,
                "margin_used": 0,
                "margin_available": 0,
                "short_limit": 0,
                "short_used": 0,
                "short_available": 0,
                "updated_at": "",
                "stale": true,
                "within_trading_hours": in_window,
                "message": message,
            }),
        }
    }

    pub async fn refresh_snapshots(
        &self,
        targets: &[(String, String, String)],
    ) -> Result<Value, ShioajiError> {
        if !self.shioaji.is_online_capable() {
            return Ok(json!({ "refreshed": 0, "offline": true, "items": [] }));
        }
        let rows = self.sync_snapshots_inner(targets).await?;
        let _ = self.record_usage().await;
        Ok(json!({ "refreshed": rows.len(), "offline": false, "items": rows }))
    }

    pub async fn refresh_contract_info(
        &self,
        region: &str,
        code: &str,
        security_type: &str,
    ) -> bool {
        if !self.shioaji.is_online_capable() {
            return false;
        }
        let reg_u = region.trim().to_uppercase();
        let code_u = code.trim().to_uppercase();
        let candidates: Vec<&str> = if security_type.trim().is_empty() {
            vec!["STK", "IND"]
        } else {
            vec![security_type.trim()]
        };
        for sec in candidates {
            if let Ok(Some(info)) = self.shioaji.get_contract_info(&code_u, &reg_u, sec).await {
                let row = contract_info_val_to_catalog_row(&reg_u, &sec.to_uppercase(), &code_u, &info);
                let _ = self.storage.upsert_contract_catalog(&[row]);
                return true;
            }
        }
        false
    }

    pub async fn fetch_and_cache_kbars(
        &self,
        region: &str,
        code: &str,
        start: &str,
        end: &str,
        security_type: &str,
    ) -> Result<usize, ShioajiError> {
        self.reset_counters_if_needed();
        {
            let c = self.counters.lock().unwrap_or_else(|e| e.into_inner());
            if c.kbars_count >= INTRADAY_KBARS_DAILY_LIMIT {
                return Err(ShioajiError::rate_limit("kbars", INTRADAY_KBARS_DAILY_LIMIT));
            }
        }
        self.check_quota_guard().await?;

        let today = taipei_today();
        let eff_end = if end.trim().is_empty() {
            today.format("%Y-%m-%d").to_string()
        } else {
            end.trim().to_string()
        };
        let eff_start = if start.trim().is_empty() {
            (today - Duration::days(30)).format("%Y-%m-%d").to_string()
        } else {
            start.trim().to_string()
        };
        let reg_u = region.trim().to_uppercase();
        let code_u = code.trim().to_uppercase();
        let sec_u = if security_type.trim().is_empty() {
            "STK".to_string()
        } else {
            security_type.trim().to_uppercase()
        };

        let mut contract = self.shioaji.get_contract(&code_u, &reg_u, &sec_u).await?;
        if contract.is_none() && sec_u == "STK" {
            contract = self.shioaji.get_contract(&code_u, &reg_u, "IND").await?;
        }
        let Some(bc) = contract else {
            return Ok(0);
        };

        let kb = self.shioaji.kbars(&bc, &eff_start, &eff_end).await?;
        {
            let mut c = self.counters.lock().unwrap_or_else(|e| e.into_inner());
            c.kbars_count += 1;
        }

        let dts = arr_field(&kb, "datetime");
        let ts_alt = arr_field(&kb, "ts");
        let time_col = if !dts.is_empty() { dts } else { ts_alt };
        let opens = arr_field(&kb, "Open");
        let highs = arr_field(&kb, "High");
        let lows = arr_field(&kb, "Low");
        let closes = arr_field(&kb, "Close");
        let volumes = arr_field(&kb, "Volume");
        let amounts = arr_field(&kb, "Amount");
        let sessions = arr_field(&kb, "Session");

        let rows: Vec<KBarRow> = time_col
            .iter()
            .enumerate()
            .map(|(i, ts_v)| KBarRow {
                region: reg_u.clone(),
                code: code_u.clone(),
                ts: val_ts_ns(Some(ts_v)),
                open: val_f64(opens.get(i)).unwrap_or(0.0),
                high: val_f64(highs.get(i)).unwrap_or(0.0),
                low: val_f64(lows.get(i)).unwrap_or(0.0),
                close: val_f64(closes.get(i)).unwrap_or(0.0),
                volume: val_i64(volumes.get(i)).unwrap_or(0),
                amount: val_f64(amounts.get(i)).unwrap_or(0.0),
                session: val_i64(sessions.get(i)).unwrap_or(0),
            })
            .collect();
        let cnt = rows.len();
        let _ = self.storage.upsert_kbars(&rows);
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn fetch_ticks(
        &self,
        region: &str,
        code: &str,
        date: &str,
        last_cnt: Option<i32>,
        time_start: &str,
        time_end: &str,
    ) -> Result<Value, ShioajiError> {
        self.reset_counters_if_needed();
        let reg_u = if region.trim().is_empty() {
            "TW".to_string()
        } else {
            region.trim().to_uppercase()
        };
        let code_u = code.trim().to_uppercase();
        let eff_date = if date.trim().is_empty() {
            taipei_today().format("%Y-%m-%d").to_string()
        } else {
            date.trim().to_string()
        };

        let cur_used = self
            .counters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ticks_count;
        if !self.shioaji.is_online_capable() {
            return Ok(json!({
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": true,
                "remaining_daily_quota": INTRADAY_TICKS_DAILY_LIMIT.saturating_sub(cur_used),
                "items": [],
            }));
        }
        if cur_used >= INTRADAY_TICKS_DAILY_LIMIT {
            return Err(ShioajiError::rate_limit("ticks", INTRADAY_TICKS_DAILY_LIMIT));
        }

        self.check_quota_guard().await?;
        let Some(bc) = self.shioaji.get_contract(&code_u, &reg_u, "STK").await? else {
            return Ok(json!({
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": false,
                "remaining_daily_quota": INTRADAY_TICKS_DAILY_LIMIT.saturating_sub(cur_used),
                "items": [],
            }));
        };

        let ticks = self
            .shioaji
            .ticks(&bc, &eff_date, last_cnt, time_start, time_end)
            .await?;
        let new_used = {
            let mut c = self.counters.lock().unwrap_or_else(|e| e.into_inner());
            c.ticks_count += 1;
            c.ticks_count
        };
        let _ = self.record_usage().await;

        let ts_col = {
            let t = arr_field(&ticks, "ts");
            if !t.is_empty() {
                t
            } else {
                arr_field(&ticks, "datetime")
            }
        };
        let closes = arr_field(&ticks, "close");
        let volumes = arr_field(&ticks, "volume");
        let bids = arr_field(&ticks, "bid_price");
        let bid_vols = arr_field(&ticks, "bid_volume");
        let asks = arr_field(&ticks, "ask_price");
        let ask_vols = arr_field(&ticks, "ask_volume");
        let tick_types = arr_field(&ticks, "tick_type");

        let count = ts_col.len().min(5000);
        let mut items = Vec::with_capacity(count);
        for i in 0..count {
            items.push(json!({
                "ts": val_ts_ns(ts_col.get(i)),
                "close": val_f64(closes.get(i)).unwrap_or(0.0),
                "volume": val_i64(volumes.get(i)).unwrap_or(0),
                "bid_price": val_f64(bids.get(i)),
                "bid_volume": val_i64(bid_vols.get(i)),
                "ask_price": val_f64(asks.get(i)),
                "ask_volume": val_i64(ask_vols.get(i)),
                "tick_type": val_i64(tick_types.get(i)).unwrap_or(0),
            }));
        }

        Ok(json!({
            "region": reg_u,
            "code": code_u,
            "date": eff_date,
            "offline": false,
            "remaining_daily_quota": INTRADAY_TICKS_DAILY_LIMIT.saturating_sub(new_used),
            "items": items,
        }))
    }

    pub async fn refresh_index_components(&self, index_code: &str) -> Result<(usize, usize), ShioajiError> {
        let res = self.sync_index_components_inner(index_code).await?;
        let _ = self.record_usage().await;
        Ok(res)
    }

    pub async fn refresh_scanners(
        &self,
        scanner_type: &str,
        date: &str,
        count: u32,
        descending: bool,
    ) -> Result<(String, usize), ShioajiError> {
        let res = self
            .sync_scanners_inner(scanner_type, date, count, descending)
            .await?;
        let _ = self.record_usage().await;
        Ok(res)
    }

    pub async fn refresh_daily_quotes(&self, date: &str) -> Result<usize, ShioajiError> {
        let cnt = self.sync_daily_quotes_inner(date).await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_punish(&self) -> Result<usize, ShioajiError> {
        let cnt = self.sync_punish_inner().await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_notice(&self) -> Result<usize, ShioajiError> {
        let cnt = self.sync_notice_inner().await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_credit(&self, codes: &[String]) -> Result<(usize, usize), ShioajiError> {
        let res = self.sync_credit_inner(codes).await?;
        let _ = self.record_usage().await;
        Ok(res)
    }

    pub async fn refresh_profit_loss_summary(
        &self,
        begin_date: &str,
        end_date: &str,
    ) -> Result<usize, ShioajiError> {
        let today = taipei_today();
        let eff_end = if end_date.trim().is_empty() {
            today.format("%Y-%m-%d").to_string()
        } else {
            end_date.trim().to_string()
        };
        let eff_begin = if begin_date.trim().is_empty() {
            (today - Duration::days(DEFAULT_SYNC_LOOKBACK_DAYS))
                .format("%Y-%m-%d")
                .to_string()
        } else {
            begin_date.trim().to_string()
        };
        let Some(acc) = self.shioaji.stock_account().await? else {
            return Err(ShioajiError::unsigned_account());
        };
        if !acc.get("signed").and_then(Value::as_bool).unwrap_or(false) {
            return Err(ShioajiError::unsigned_account());
        }
        let cnt = self
            .sync_pl_summary_inner(&acc, &eff_begin, &eff_end)
            .await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }
}

// =============================================================================
// Background Async Sync Job Manager (SSE progress / done / error + cancel)
// =============================================================================

struct JobEntry {
    state: SyncJobState,
    cancel: Arc<AtomicBool>,
    history: Vec<SyncSseEvent>,
    tx: broadcast::Sender<SyncSseEvent>,
}

#[derive(Clone)]
pub struct SyncJobManager {
    service: SyncService,
    jobs: Arc<Mutex<HashMap<String, JobEntry>>>,
}

impl SyncJobManager {
    pub fn new(service: SyncService) -> Self {
        Self {
            service,
            jobs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn start_job(&self, params: SyncRequestParams) -> String {
        let job_id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _) = broadcast::channel(256);
        let state = SyncJobState {
            job_id: job_id.clone(),
            status: "running".to_string(),
            message: "準備啟動同步…".to_string(),
            fraction: Some(0.0),
            started_at: taipei_iso_now(),
            finished_at: String::new(),
            report: None,
            error: None,
        };

        {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                job_id.clone(),
                JobEntry {
                    state,
                    cancel: cancel.clone(),
                    history: Vec::new(),
                    tx: tx.clone(),
                },
            );
        }

        let mgr = self.clone();
        let jid = job_id.clone();
        tokio::spawn(async move {
            let res = mgr
                .service
                .run_incremental_sync(&params, &cancel, |message, fraction| {
                    let ev = SyncSseEvent {
                        event: "progress".to_string(),
                        data: json!({
                            "job_id": jid,
                            "message": message,
                            "fraction": fraction.unwrap_or(0.0),
                        }),
                    };
                    let mut guard = mgr.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = guard.get_mut(&jid) {
                        entry.state.message = message;
                        entry.state.fraction = fraction;
                        entry.history.push(ev.clone());
                        let _ = entry.tx.send(ev);
                    }
                })
                .await;

            let mut guard = mgr.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get_mut(&jid) {
                entry.state.finished_at = taipei_iso_now();
                match res {
                    Ok(report) => {
                        entry.state.status = if report.cancelled {
                            "cancelled".to_string()
                        } else {
                            "done".to_string()
                        };
                        if !report.cancelled {
                            entry.state.fraction = Some(1.0);
                        }
                        let ev = SyncSseEvent {
                            event: "done".to_string(),
                            data: json!({
                                "job_id": jid,
                                "status": entry.state.status,
                                "report": report,
                            }),
                        };
                        entry.state.report = Some(report);
                        entry.history.push(ev.clone());
                        let _ = entry.tx.send(ev);
                    }
                    Err(err) => {
                        let safe = sanitize_error_message(&err.message);
                        entry.state.status = "error".to_string();
                        entry.state.error = Some(safe.clone());
                        entry.state.message = safe.clone();
                        let ev = SyncSseEvent {
                            event: "error".to_string(),
                            data: json!({
                                "job_id": jid,
                                "message": safe,
                            }),
                        };
                        entry.history.push(ev.clone());
                        let _ = entry.tx.send(ev);
                    }
                }
            }
        });

        job_id
    }

    pub fn get_job(&self, job_id: &str) -> Option<SyncJobState> {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(job_id).map(|e| e.state.clone())
    }

    pub fn cancel_job(&self, job_id: &str) -> bool {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(job_id) {
            entry.cancel.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn subscribe(
        &self,
        job_id: &str,
    ) -> Option<(Vec<SyncSseEvent>, broadcast::Receiver<SyncSseEvent>)> {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(job_id)
            .map(|e| (e.history.clone(), e.tx.subscribe()))
    }
}

// =============================================================================
// JSON Conversion Helpers
// =============================================================================

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn arr_field<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn val_i64(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::Bool(b)) => Some(if *b { 1 } else { 0 }),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn val_bool_int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Bool(true)) => 1,
        Some(Value::Number(n)) if n.as_i64().unwrap_or(0) != 0 => 1,
        _ => 0,
    }
}

fn date_str(v: Option<&Value>) -> String {
    let s = val_str(v);
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        return format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]);
    }
    s[..s.len().min(10)].to_string()
}

fn val_ts_ns(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if let Ok(num) = trimmed.parse::<i64>() {
                return num;
            }
            if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
                return dt.timestamp_nanos_opt().unwrap_or(0);
            }
            for fmt in [
                "%Y-%m-%dT%H:%M:%S%.f",
                "%Y-%m-%d %H:%M:%S%.f",
                "%Y-%m-%dT%H:%M:%S",
                "%Y-%m-%d %H:%M:%S",
            ] {
                if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
                    let utc = chrono::Utc.from_utc_datetime(&ndt);
                    return utc.timestamp_nanos_opt().unwrap_or(0);
                }
            }
            0
        }
        _ => 0,
    }
}

fn contract_info_val_to_catalog_row(
    region: &str,
    security_type: &str,
    code: &str,
    info: &Value,
) -> ContractCatalogRow {
    let default_currency = if region == "TW" { "TWD" } else { "USD" };
    let name_raw = val_str(info.get("name"));
    let currency_raw = val_str(info.get("currency"));
    ContractCatalogRow {
        region: region.to_uppercase(),
        security_type: security_type.to_uppercase(),
        code: code.to_uppercase(),
        exchange: val_str(info.get("exchange")),
        name: if name_raw.is_empty() {
            code.to_uppercase()
        } else {
            name_raw
        },
        category: val_str(info.get("category")),
        currency: if currency_raw.is_empty() {
            default_currency.to_string()
        } else {
            currency_raw
        },
        reference: val_f64(info.get("reference")),
        limit_up: val_f64(info.get("limit_up")),
        limit_down: val_f64(info.get("limit_down")),
        day_trade: val_str(info.get("day_trade")),
        margin_loan_ratio: val_f64(info.get("margin_loan_ratio")),
        short_margin_ratio: val_f64(info.get("short_margin_ratio")),
        margin_shortable: val_bool_int(info.get("margin_shortable")),
        sbl_shortable: val_bool_int(info.get("sbl_shortable")),
        disposition_level: val_i64(info.get("disposition_level")).unwrap_or(0),
        attention_flag: val_bool_int(info.get("attention_flag")),
        etf_constituent: val_bool_int(info.get("etf_constituent")),
        trading_suspended: val_bool_int(info.get("trading_suspended")),
        industry_l1: val_str(info.get("industry_l1")),
        industry_l2: val_str(info.get("industry_l2")),
        fund_category: val_str(info.get("fund_category")),
        fund_sponsor: val_str(info.get("fund_sponsor")),
        expense_ratio: val_f64(info.get("expense_ratio")),
        dividend_frequency: val_str(info.get("dividend_frequency")),
        update_date: date_str(info.get("update_date")),
    }
}

fn snapshot_val_to_row(region: &str, security_type: &str, snap: &Value) -> MarketSnapshotRow {
    MarketSnapshotRow {
        region: region.to_uppercase(),
        security_type: security_type.to_uppercase(),
        code: val_str(snap.get("code")).to_uppercase(),
        exchange: val_str(snap.get("exchange")),
        ts: val_ts_ns(snap.get("ts").or_else(|| snap.get("datetime"))),
        trade_date: date_str(snap.get("trade_date").or_else(|| snap.get("datetime"))),
        session: val_str(snap.get("session")),
        open: val_f64(snap.get("open")),
        high: val_f64(snap.get("high")),
        low: val_f64(snap.get("low")),
        close: val_f64(snap.get("close")),
        reference: val_f64(snap.get("reference")),
        change_price: val_f64(snap.get("change_price")),
        change_rate: val_f64(snap.get("change_rate")),
        change_type: val_str(snap.get("change_type")),
        average_price: val_f64(snap.get("average_price")),
        volume: val_i64(snap.get("volume")),
        total_volume: val_i64(snap.get("total_volume")),
        amount: val_f64(snap.get("amount")),
        total_amount: val_f64(snap.get("total_amount")),
        yesterday_volume: val_f64(snap.get("yesterday_volume")),
        volume_ratio: val_f64(snap.get("volume_ratio")),
        buy_price: val_f64(snap.get("buy_price")),
        buy_volume: val_f64(snap.get("buy_volume")),
        sell_price: val_f64(snap.get("sell_price")),
        sell_volume: val_f64(snap.get("sell_volume")),
        ext_close: val_f64(snap.get("ext_close")),
        ext_high: val_f64(snap.get("ext_high")),
        ext_low: val_f64(snap.get("ext_low")),
    }
}
