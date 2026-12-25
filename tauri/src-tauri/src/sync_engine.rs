//! Async read-only sync engine and SSE background job manager.
//!
//! Coordinates rate-limited (`250ms`), quota-guarded (`80%` of 500 MB), and cancellable
//! incremental sync jobs across all scopes (`account`, `positions`, `realized`, `summary`,
//! `trading_limits`, `contracts`, `snapshots`, `daily_quotes`, `scanners`, `risk`/`regulatory`,
//! `credit`, `index`/`index_components`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Duration as ChronoDuration;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::config::{
    is_tw_trading_limits_window, sanitize_error_message, taipei_now_display, taipei_now_iso,
    taipei_today, taipei_today_str, DEFAULT_USAGE_LIMIT_MB, USAGE_WARNING_RATIO,
};
use crate::shioaji::{
    normalize_date_str, parse_datetime_to_epoch_ns, val_opt_f64, val_opt_i64, val_str,
    ShioajiClient, ShioajiError, SjAccount, SjContractRef,
};
use crate::storage::{
    chunk_date_range, ContractCatalogRow, CreditEnquireRow, DailyQuoteRow, IndexComponentRow,
    IndexIndustryGroupRow, KBarRow, MarketSnapshotRow, NoticeRow, PositionDetailRow, PositionRow,
    ProfitLossDetailRow, ProfitLossRow, ProfitLossSummaryRow, PunishRow, ScannerSnapshotRow,
    SettlementRow, ShortStockSourceRow, Storage, TradingLimitsRow,
};

const API_THROTTLE: Duration = Duration::from_millis(250);
const SNAPSHOT_BATCH_SIZE: usize = 200;
const INTRADAY_TICKS_DAILY_LIMIT: u32 = 10;
const INTRADAY_KBARS_DAILY_LIMIT: u32 = 270;
const DEFAULT_SYNC_LOOKBACK_DAYS: i64 = 90;

#[derive(Debug, Clone, Deserialize)]
pub struct SyncJobRequest {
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
        "realized".to_string(),
        "positions".to_string(),
        "summary".to_string(),
        "trading_limits".to_string(),
        "regulatory".to_string(),
        "index".to_string(),
    ]
}

#[derive(Debug, Clone, Default, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone)]
pub struct SyncSseEvent {
    pub event: String,
    pub data: Value,
}

struct DailyCounters {
    date: String,
    ticks_count: u32,
    kbars_count: u32,
}

struct JobEntry {
    state: SyncJobState,
    cancel_flag: Arc<AtomicBool>,
    tx: broadcast::Sender<SyncSseEvent>,
}

/// Coordinates all read-only Shioaji synchronization operations and background SSE jobs.
#[derive(Clone)]
pub struct SyncEngine {
    storage: Storage,
    shioaji: ShioajiClient,
    throttle_lock: Arc<tokio::sync::Mutex<Option<Instant>>>,
    daily_counters: Arc<Mutex<DailyCounters>>,
    jobs: Arc<Mutex<HashMap<String, JobEntry>>>,
}

impl SyncEngine {
    pub fn new(storage: Storage, shioaji: ShioajiClient) -> Self {
        Self {
            storage,
            shioaji,
            throttle_lock: Arc::new(tokio::sync::Mutex::new(None)),
            daily_counters: Arc::new(Mutex::new(DailyCounters {
                date: taipei_today_str(),
                ticks_count: 0,
                kbars_count: 0,
            })),
            jobs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn shioaji(&self) -> &ShioajiClient {
        &self.shioaji
    }

    async fn throttle(&self, cancel: Option<&AtomicBool>) -> Result<(), ShioajiError> {
        let mut last = self.throttle_lock.lock().await;
        if let Some(prev) = *last {
            if let Some(remaining) = API_THROTTLE.checked_sub(prev.elapsed()) {
                tokio::time::sleep(remaining).await;
            }
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(ShioajiError::new("SYNC_CANCELLED", "同步已中止", 499));
        }
        *last = Some(Instant::now());
        Ok(())
    }

    fn reset_daily_if_needed(&self) {
        let today = taipei_today_str();
        let mut guard = self
            .daily_counters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.date != today {
            guard.date = today;
            guard.ticks_count = 0;
            guard.kbars_count = 0;
        }
    }

    pub async fn record_usage(&self) -> (f64, f64, i64) {
        let Ok(usage) = self.shioaji.usage().await else {
            return (0.0, DEFAULT_USAGE_LIMIT_MB, 0);
        };
        #[allow(clippy::cast_precision_loss)]
        let used_mb = (usage.bytes as f64) / (1024.0 * 1024.0);
        #[allow(clippy::cast_precision_loss)]
        let limit_mb = if usage.limit_bytes > 0 {
            (usage.limit_bytes as f64) / (1024.0 * 1024.0)
        } else {
            DEFAULT_USAGE_LIMIT_MB
        };
        let used_str = format!("{used_mb:.2}");
        let limit_str = format!("{limit_mb:.0}");
        let conn_str = usage.connections.to_string();
        let _ = self.storage.set_meta_pairs(&[
            ("last_usage_mb", &used_str),
            ("last_usage_limit_mb", &limit_str),
            ("last_usage_connections", &conn_str),
        ]);
        (used_mb, limit_mb, usage.connections)
    }

    async fn check_quota_guard(&self) -> Result<(f64, f64), ShioajiError> {
        let (used_mb, limit_mb, _) = self.record_usage().await;
        if limit_mb > 0.0 && (used_mb / limit_mb) >= USAGE_WARNING_RATIO {
            return Err(ShioajiError::quota_guard(used_mb, limit_mb));
        }
        Ok((used_mb, limit_mb))
    }

    pub async fn get_usage_status(&self, refresh: bool) -> Value {
        if refresh && self.shioaji.can_go_online() {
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

    // ---------------- Background Sync Jobs ----------------
    pub fn start_job(&self, req: SyncJobRequest) -> String {
        let job_id = Uuid::new_v4().simple().to_string()[..12].to_string();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = broadcast::channel(64);
        let initial = SyncJobState {
            job_id: job_id.clone(),
            status: "running".to_string(),
            message: "準備啟動同步…".to_string(),
            fraction: Some(0.0),
            started_at: taipei_now_iso(),
            finished_at: String::new(),
            report: None,
            error: None,
        };
        {
            let mut jobs = self
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            jobs.insert(
                job_id.clone(),
                JobEntry {
                    state: initial,
                    cancel_flag: Arc::clone(&cancel_flag),
                    tx: tx.clone(),
                },
            );
        }

        let engine = self.clone();
        let id_clone = job_id.clone();
        tokio::spawn(async move {
            engine.run_job_task(&id_clone, req, cancel_flag, tx).await;
        });

        job_id
    }

    pub fn get_job(&self, job_id: &str) -> Option<SyncJobState> {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        jobs.get(job_id).map(|e| e.state.clone())
    }

    pub fn cancel_job(&self, job_id: &str) -> bool {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = jobs.get(job_id) {
            entry.cancel_flag.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    pub fn cancel_all(&self) {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in jobs.values() {
            entry.cancel_flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn subscribe_job(
        &self,
        job_id: &str,
    ) -> Option<(SyncJobState, broadcast::Receiver<SyncSseEvent>)> {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        jobs.get(job_id)
            .map(|e| (e.state.clone(), e.tx.subscribe()))
    }

    async fn run_job_task(
        &self,
        job_id: &str,
        req: SyncJobRequest,
        cancel_flag: Arc<AtomicBool>,
        tx: broadcast::Sender<SyncSseEvent>,
    ) {
        let emit = |msg: &str, fraction: Option<f64>| {
            {
                let mut jobs = self
                    .jobs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(entry) = jobs.get_mut(job_id) {
                    entry.state.message = msg.to_string();
                    entry.state.fraction = fraction;
                }
            }
            let _ = tx.send(SyncSseEvent {
                event: "progress".to_string(),
                data: json!({
                    "job_id": job_id,
                    "message": msg,
                    "fraction": fraction,
                }),
            });
        };

        match self.execute_incremental_sync(&req, &cancel_flag, &emit).await {
            Ok(report) => {
                let status = if report.cancelled { "cancelled" } else { "done" };
                {
                    let mut jobs = self
                        .jobs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(entry) = jobs.get_mut(job_id) {
                        entry.state.status = status.to_string();
                        entry.state.finished_at = taipei_now_iso();
                        if !report.cancelled {
                            entry.state.fraction = Some(1.0);
                        }
                        entry.state.report = Some(report.clone());
                    }
                }
                let _ = tx.send(SyncSseEvent {
                    event: "done".to_string(),
                    data: json!({
                        "job_id": job_id,
                        "status": status,
                        "report": report,
                    }),
                });
            }
            Err(err) => {
                let safe_msg = sanitize_error_message(&err.message);
                {
                    let mut jobs = self
                        .jobs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(entry) = jobs.get_mut(job_id) {
                        entry.state.status = "error".to_string();
                        entry.state.error = Some(safe_msg.clone());
                        entry.state.message.clone_from(&safe_msg);
                        entry.state.finished_at = taipei_now_iso();
                    }
                }
                let _ = tx.send(SyncSseEvent {
                    event: "error".to_string(),
                    data: json!({
                        "job_id": job_id,
                        "message": safe_msg,
                    }),
                });
            }
        }
    }

    async fn execute_incremental_sync<F>(
        &self,
        req: &SyncJobRequest,
        cancel: &AtomicBool,
        emit: &F,
    ) -> Result<SyncReport, ShioajiError>
    where
        F: Fn(&str, Option<f64>),
    {
        let today = taipei_today();
        let eff_end = if req.end_date.trim().is_empty() {
            today.format("%Y-%m-%d").to_string()
        } else {
            req.end_date.trim().to_string()
        };
        let eff_begin = if req.begin_date.trim().is_empty() {
            (today - ChronoDuration::days(DEFAULT_SYNC_LOOKBACK_DAYS))
                .format("%Y-%m-%d")
                .to_string()
        } else {
            req.begin_date.trim().to_string()
        };
        let scopes: HashSet<String> = req
            .scopes
            .iter()
            .map(|s| s.trim().to_lowercase())
            .collect();

        let mut report = SyncReport::default();
        emit("連線至永豐金 Shioaji（唯讀模式）…", Some(0.03));

        if !self.shioaji.can_go_online() {
            return Err(ShioajiError::missing_credentials());
        }

        let acc = self.shioaji.primary_stock_account().await?;
        if let Some(ref a) = acc {
            let _ = self
                .storage
                .set_meta("signed", if a.signed { "true" } else { "false" });
        }

        let mut all_codes: HashSet<String> = HashSet::new();

        let res = self
            .run_all_scopes(
                acc.as_ref(),
                &scopes,
                &eff_begin,
                &eff_end,
                req.fetch_details,
                req.force,
                &mut report,
                &mut all_codes,
                cancel,
                emit,
            )
            .await;

        if let Err(err) = res {
            if err.code == "SYNC_CANCELLED" {
                report.cancelled = true;
                emit("已中止同步（已完成資料皆已寫入本地快取）", None);
                return Ok(report);
            }
            return Err(err);
        }

        if !all_codes.is_empty() || scopes.contains("contracts") {
            emit("補齊商品名稱與主檔規格…", Some(0.95));
            let mut target_codes = all_codes;
            if scopes.contains("contracts") {
                for c in self.storage.get_tracked_tw_stock_codes().unwrap_or_default() {
                    target_codes.insert(c);
                }
            }
            let code_vec: Vec<String> = target_codes.into_iter().collect();
            report.contracts_resolved = self
                .resolve_missing_contracts(&code_vec, cancel)
                .await
                .unwrap_or(0);
        }

        let (used_mb, limit_mb, _) = self.record_usage().await;
        report.usage_mb = Some(round2(used_mb));
        report.usage_limit_mb = Some(round2(limit_mb));
        let _ = self.storage.set_meta("last_sync_at", &taipei_now_display());
        emit("同步完成！", Some(1.0));
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_all_scopes<F>(
        &self,
        acc: Option<&SjAccount>,
        scopes: &HashSet<String>,
        begin_date: &str,
        end_date: &str,
        fetch_details: bool,
        force: bool,
        report: &mut SyncReport,
        all_codes: &mut HashSet<String>,
        cancel: &AtomicBool,
        emit: &F,
    ) -> Result<(), ShioajiError>
    where
        F: Fn(&str, Option<f64>),
    {
        if scopes.contains("realized") {
            let a = require_signed(acc)?;
            self.sync_realized(
                a,
                begin_date,
                end_date,
                fetch_details,
                force,
                report,
                all_codes,
                cancel,
                emit,
            )
            .await?;
        }

        if scopes.contains("summary") {
            if let Some(a) = acc.filter(|a| a.signed) {
                emit("同步官方已實現損益彙總…", Some(0.46));
                let (summaries_synced, summary_calls) = self
                    .sync_profit_loss_summary_inner(a, begin_date, end_date, Some(cancel))
                    .await?;
                report.summaries_synced = summaries_synced;
                report.api_calls += summary_calls;
            }
        }

        if scopes.contains("positions") || scopes.contains("account") {
            let a = require_signed(acc)?;
            self.sync_positions_and_account(a, report, all_codes, cancel, emit)
                .await?;
        }

        if scopes.contains("trading_limits") || scopes.contains("account") {
            let (ok, msg) = self.sync_trading_limits_inner(acc, Some(cancel)).await;
            report.trading_limits_synced = ok;
            if ok {
                report.api_calls += 1;
            } else if !msg.is_empty() {
                report.warnings.push(msg);
            }
        }

        if scopes.contains("regulatory") || scopes.contains("risk") {
            emit("同步全市場處置股與注意股…", Some(0.72));
            report.punish_synced = self.sync_punish_inner(Some(cancel)).await?;
            report.notice_synced = self.sync_notice_inner(Some(cancel)).await?;
            report.api_calls += 2;
        }

        if scopes.contains("index") || scopes.contains("index_components") {
            emit("同步加權與櫃買大盤結構…", Some(0.78));
            for idx_code in ["IX0001", "IX0043"] {
                let (e_cnt, _) = self
                    .sync_index_components_inner(idx_code, Some(cancel))
                    .await?;
                report.index_components_synced += e_cnt;
                report.api_calls += 1;
            }
        }

        if scopes.contains("daily_quotes") {
            emit("同步全市場盤後每日行情…", Some(0.84));
            report.daily_quotes_synced = self.sync_daily_quotes_inner("", Some(cancel)).await?;
            report.api_calls += 1;
        }

        if scopes.contains("scanners") {
            emit("同步排行榜快照…", Some(0.88));
            for sc in ["AmountRank", "VolumeRank", "ChangePercentRank"] {
                let (_, cnt) = self
                    .sync_scanners_inner(sc, "", true, 50, Some(cancel))
                    .await?;
                report.scanners_synced += cnt;
                report.api_calls += 1;
            }
        }

        if scopes.contains("credit") || scopes.contains("risk") {
            emit("同步持股與自選股資券餘額…", Some(0.91));
            let tracked = self.storage.get_tracked_tw_stock_codes().unwrap_or_default();
            if !tracked.is_empty() {
                let (c_cnt, _) = self.sync_credit_inner(&tracked, Some(cancel)).await?;
                report.credit_synced = c_cnt;
                report.api_calls += 2;
            }
        }

        if scopes.contains("snapshots") {
            emit("同步自選股市場快照…", Some(0.93));
            let mut targets = Vec::new();
            for wl in self.storage.list_watchlists().unwrap_or_default() {
                for item in self.storage.list_watchlist_items(wl.id).unwrap_or_default() {
                    targets.push((item.region, item.security_type, item.code));
                }
            }
            let snaps = self.sync_snapshots_inner(&targets, Some(cancel)).await?;
            report.snapshots_synced = snaps.len();
            report.api_calls += targets.len().div_ceil(SNAPSHOT_BATCH_SIZE);
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn sync_realized<F>(
        &self,
        acc: &SjAccount,
        begin_date: &str,
        end_date: &str,
        fetch_details: bool,
        force: bool,
        report: &mut SyncReport,
        all_codes: &mut HashSet<String>,
        cancel: &AtomicBool,
        emit: &F,
    ) -> Result<(), ShioajiError>
    where
        F: Fn(&str, Option<f64>),
    {
        let chunks = self
            .storage
            .missing_date_ranges(begin_date, end_date, fetch_details, force, 3)
            .map_err(|e| ShioajiError::new("INVALID_DATE_RANGE", e.to_string(), 400))?;
        report.chunks_requested = chunks.len();
        if chunks.is_empty() {
            report.chunks_skipped_cache = true;
            emit("歷史已實現區間皆已快取，略過重複抓取…", Some(0.35));
            return Ok(());
        }

        let total_chunks = chunks.len().max(1);
        for (idx, (c_start, c_end)) in chunks.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ShioajiError::new("SYNC_CANCELLED", "同步已中止", 499));
            }
            #[allow(clippy::cast_precision_loss)]
            let base_frac = 0.08 + 0.37 * (idx as f64 / total_chunks as f64);
            emit(
                &format!(
                    "同步已實現損益 ({}/{})：{c_start} ~ {c_end}…",
                    idx + 1,
                    chunks.len()
                ),
                Some(base_frac),
            );

            self.throttle(Some(cancel)).await?;
            let raw_items = self.shioaji.profit_loss(acc, c_start, c_end).await?;
            report.api_calls += 1;

            // Keep TW StockProfitLoss items (those with `dseq`).
            let stock_items: Vec<&Value> = raw_items
                .iter()
                .filter(|v| v.get("dseq").is_some())
                .collect();

            let mut seen_counter: HashMap<String, usize> = HashMap::new();
            let mut batch_rows: Vec<ProfitLossRow> = Vec::with_capacity(stock_items.len());
            for item in &stock_items {
                let d_str = normalize_date_str(&val_str(item.get("date")));
                let code = val_str(item.get("code"));
                let qty = val_opt_i64(item.get("quantity")).unwrap_or(0);
                let price = val_opt_f64(item.get("price")).unwrap_or(0.0);
                let pnl = val_opt_f64(item.get("pnl")).unwrap_or(0.0);
                let pr_ratio = val_opt_f64(item.get("pr_ratio"))
                    .or_else(|| val_opt_f64(item.get("pnl_pct")).map(|p| p / 100.0))
                    .unwrap_or(0.0);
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
                #[allow(clippy::cast_precision_loss)]
                let span = 0.37 / (total_chunks as f64);
                for (i, (raw_item, (pl_id, has_details))) in
                    stock_items.iter().zip(db_refs.iter()).enumerate()
                {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(ShioajiError::new("SYNC_CANCELLED", "同步已中止", 499));
                    }
                    if *has_details && !force {
                        report.details_skipped_cache += 1;
                        continue;
                    }
                    let Some(detail_id) = val_opt_i64(raw_item.get("id")) else {
                        continue;
                    };
                    let code = val_str(raw_item.get("code"));
                    #[allow(clippy::cast_precision_loss)]
                    let frac = base_frac + span * ((i + 1) as f64 / stock_items.len() as f64);
                    emit(
                        &format!(
                            "抓取買入明細 ({}/{})：{}/{}（{code}）…",
                            idx + 1,
                            chunks.len(),
                            i + 1,
                            stock_items.len()
                        ),
                        Some(frac),
                    );
                    self.throttle(Some(cancel)).await?;
                    let raw_details = self.shioaji.profit_loss_detail(acc, detail_id).await?;
                    report.api_calls += 1;

                    let detail_rows: Vec<ProfitLossDetailRow> = raw_details
                        .iter()
                        .filter(|d| d.get("cost").is_some())
                        .map(|d| ProfitLossDetailRow {
                            buy_date: normalize_date_str(&val_str(d.get("date"))),
                            code: val_str(d.get("code")),
                            #[allow(clippy::cast_possible_truncation)]
                            quantity: val_opt_f64(d.get("quantity")).unwrap_or(0.0).round() as i64,
                            buy_price: val_opt_f64(d.get("price")).unwrap_or(0.0),
                            cost: val_opt_f64(d.get("cost")).unwrap_or(0.0),
                            fee: val_opt_f64(d.get("fee")).unwrap_or(0.0),
                            tax: val_opt_f64(d.get("tax")).unwrap_or(0.0),
                            ex_dividend_amt: val_opt_f64(d.get("ex_dividend_amt")).unwrap_or(0.0),
                            interest: val_opt_f64(d.get("interest")).unwrap_or(0.0),
                            dseq: val_str(d.get("dseq")),
                            trade_type: val_str(d.get("trade_type")),
                            cond: val_str(d.get("cond")),
                        })
                        .collect();

                    self.storage
                        .replace_profit_loss_details(*pl_id, &detail_rows)
                        .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
                    report.details_fetched += 1;
                }
            }

            let count_i64 = i64::try_from(batch_rows.len()).unwrap_or(0);
            let _ = self
                .storage
                .record_sync_range(c_start, c_end, count_i64, fetch_details);
        }

        Ok(())
    }

    async fn sync_profit_loss_summary_inner(
        &self,
        acc: &SjAccount,
        begin_date: &str,
        end_date: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<(usize, usize), ShioajiError> {
        let chunks = chunk_date_range(begin_date, end_date)
            .map_err(|e| ShioajiError::new("INVALID_DATE_RANGE", e.to_string(), 400))?;
        let mut total_rows = 0usize;
        for (chunk_begin, chunk_end) in &chunks {
            self.throttle(cancel).await?;
            let res = self
                .shioaji
                .profit_loss_summary(acc, chunk_begin, chunk_end)
                .await?;
            let items = res
                .get("profitloss_sum")
                .or_else(|| res.get("profitloss_summary"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            let rows: Vec<ProfitLossSummaryRow> = items
                .iter()
                .filter(|v| v.get("entry_cost").is_some())
                .map(|v| {
                    let cond_raw = val_str(v.get("cond"));
                    ProfitLossSummaryRow {
                        begin_date: chunk_begin.clone(),
                        end_date: chunk_end.clone(),
                        code: val_str(v.get("code")),
                        cond: if cond_raw.is_empty() {
                            "Cash".to_string()
                        } else {
                            cond_raw
                        },
                        quantity: val_opt_i64(v.get("quantity")).unwrap_or(0),
                        entry_price: val_opt_f64(v.get("entry_price")).unwrap_or(0.0),
                        cover_price: val_opt_f64(v.get("cover_price")).unwrap_or(0.0),
                        entry_cost: val_opt_f64(v.get("entry_cost")).unwrap_or(0.0),
                        cover_cost: val_opt_f64(v.get("cover_cost")).unwrap_or(0.0),
                        buy_cost: val_opt_f64(v.get("buy_cost")).unwrap_or(0.0),
                        sell_cost: val_opt_f64(v.get("sell_cost")).unwrap_or(0.0),
                        pnl: val_opt_f64(v.get("pnl")).unwrap_or(0.0),
                        pnl_pct: val_opt_f64(v.get("pnl_pct"))
                            .or_else(|| val_opt_f64(v.get("pr_ratio")))
                            .unwrap_or(0.0),
                    }
                })
                .collect();
            total_rows += rows.len();
            self.storage
                .replace_profit_loss_summaries(chunk_begin, chunk_end, &rows)
                .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        }
        Ok((total_rows, chunks.len()))
    }

    #[allow(clippy::too_many_lines)]
    async fn sync_positions_and_account<F>(
        &self,
        acc: &SjAccount,
        report: &mut SyncReport,
        all_codes: &mut HashSet<String>,
        cancel: &AtomicBool,
        emit: &F,
    ) -> Result<(), ShioajiError>
    where
        F: Fn(&str, Option<f64>),
    {
        emit("同步目前持股與逐筆買入明細…", Some(0.50));
        self.throttle(Some(cancel)).await?;
        let raw_positions = self.shioaji.positions(acc).await?;
        report.api_calls += 1;

        let stock_positions: Vec<&Value> = raw_positions
            .iter()
            .filter(|v| v.get("yd_quantity").is_some())
            .collect();

        let mut pos_rows = Vec::with_capacity(stock_positions.len());
        let mut detail_rows = Vec::new();
        let total_pos = stock_positions.len().max(1);

        for (i, pos) in stock_positions.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ShioajiError::new("SYNC_CANCELLED", "同步已中止", 499));
            }
            let code = val_str(pos.get("code"));
            if !code.is_empty() {
                all_codes.insert(code.clone());
            }
            pos_rows.push(PositionRow {
                code: code.clone(),
                cond: val_str(pos.get("cond")),
                direction: val_str(pos.get("direction")),
                quantity: val_opt_i64(pos.get("quantity")).unwrap_or(0),
                avg_price: val_opt_f64(pos.get("price")).unwrap_or(0.0),
                last_price: val_opt_f64(pos.get("last_price")).unwrap_or(0.0),
                pnl: val_opt_f64(pos.get("pnl")).unwrap_or(0.0),
                yd_quantity: val_opt_i64(pos.get("yd_quantity")).unwrap_or(0),
            });

            if let Some(detail_id) = val_opt_i64(pos.get("id")) {
                #[allow(clippy::cast_precision_loss)]
                let frac = 0.52 + 0.10 * ((i + 1) as f64 / total_pos as f64);
                emit(
                    &format!("更新持股買入明細 ({}/{})：{code}…", i + 1, stock_positions.len()),
                    Some(frac),
                );
                self.throttle(Some(cancel)).await?;
                let raw_pd = self.shioaji.position_detail(acc, detail_id).await?;
                report.api_calls += 1;
                for d in raw_pd.iter().filter(|v| v.get("ex_dividends").is_some()) {
                    detail_rows.push(PositionDetailRow {
                        code: val_str(d.get("code")),
                        buy_date: normalize_date_str(&val_str(d.get("date"))),
                        quantity: val_opt_i64(d.get("quantity")).unwrap_or(0),
                        cost: val_opt_f64(d.get("price")).unwrap_or(0.0),
                        market_value: val_opt_f64(d.get("last_price")).unwrap_or(0.0),
                        pnl: val_opt_f64(d.get("pnl")).unwrap_or(0.0),
                        fee: val_opt_f64(d.get("fee")).unwrap_or(0.0),
                        ex_dividends: val_opt_f64(d.get("ex_dividends")).unwrap_or(0.0),
                        interest: val_opt_f64(d.get("interest")).unwrap_or(0.0),
                        dseq: val_str(d.get("dseq")),
                        cond: val_str(d.get("cond")),
                        direction: val_str(d.get("direction")),
                    });
                }
            }
        }

        self.storage
            .replace_positions(&pos_rows, &detail_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        report.positions_synced = pos_rows.len();

        emit("同步交割款與銀行帳戶餘額…", Some(0.64));
        self.throttle(Some(cancel)).await?;
        let raw_settlements = self.shioaji.settlements(acc).await?;
        report.api_calls += 1;
        let settlement_rows: Vec<SettlementRow> = raw_settlements
            .iter()
            .filter(|s| s.get("T").is_some())
            .map(|s| SettlementRow {
                t_day: val_opt_i64(s.get("T")).unwrap_or(0),
                date: normalize_date_str(&val_str(s.get("date"))),
                amount: val_opt_f64(s.get("amount")).unwrap_or(0.0),
            })
            .collect();
        self.storage
            .replace_settlements(&settlement_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        report.settlements_synced = settlement_rows.len();

        let mut acc_balance: Option<f64> = None;
        let mut bal_date = String::new();
        self.throttle(Some(cancel)).await?;
        match self.shioaji.account_balance(acc).await {
            Ok(bal) => {
                report.api_calls += 1;
                if let Some(v) = val_opt_f64(bal.get("acc_balance")) {
                    acc_balance = Some(v);
                    bal_date = val_str(bal.get("date"));
                }
            }
            Err(err) => {
                report
                    .warnings
                    .push(format!("銀行餘額查詢略過：{}", err.message));
            }
        }

        let total_cost: f64 = detail_rows.iter().map(|d| d.cost).sum();
        let total_mv: f64 = detail_rows.iter().map(|d| d.market_value).sum();
        let total_pnl: f64 = pos_rows.iter().map(|p| p.pnl).sum();
        let total_ex_div: f64 = detail_rows.iter().map(|d| d.ex_dividends).sum();
        let _ = self.storage.upsert_account_snapshot(
            &taipei_today_str(),
            acc_balance,
            total_cost,
            total_mv,
            total_pnl,
            total_ex_div,
        );
        if let Some(b) = acc_balance {
            let b_str = format!("{b:.0}");
            let _ = self
                .storage
                .set_meta_pairs(&[("last_balance", &b_str), ("last_balance_date", &bal_date)]);
        }

        Ok(())
    }

    async fn sync_trading_limits_inner(
        &self,
        acc: Option<&SjAccount>,
        cancel: Option<&AtomicBool>,
    ) -> (bool, String) {
        if !is_tw_trading_limits_window() {
            return (
                false,
                "僅於交易日 08:30-15:00 提供即時交易額度，已保留上次快取值。".to_string(),
            );
        }
        let Some(a) = acc.filter(|a| a.signed) else {
            return (false, "無有效已簽署證券帳號，略過交易額度查詢。".to_string());
        };
        if self.throttle(cancel).await.is_err() {
            return (false, String::new());
        }
        let tl = match self.shioaji.trading_limits(a).await {
            Ok(val) => val,
            Err(err) => {
                return (
                    false,
                    format!("交易額度暫時無法查詢（顯示快取）：{}", err.message),
                );
            }
        };
        let row = TradingLimitsRow {
            snapshot_date: taipei_today_str(),
            trading_limit: val_opt_i64(tl.get("trading_limit")).unwrap_or(0),
            trading_used: val_opt_i64(tl.get("trading_used")).unwrap_or(0),
            trading_available: val_opt_i64(tl.get("trading_available")).unwrap_or(0),
            margin_limit: val_opt_i64(tl.get("margin_limit")).unwrap_or(0),
            margin_used: val_opt_i64(tl.get("margin_used")).unwrap_or(0),
            margin_available: val_opt_i64(tl.get("margin_available")).unwrap_or(0),
            short_limit: val_opt_i64(tl.get("short_limit")).unwrap_or(0),
            short_used: val_opt_i64(tl.get("short_used")).unwrap_or(0),
            short_available: val_opt_i64(tl.get("short_available")).unwrap_or(0),
            updated_at: String::new(),
        };
        let _ = self.storage.upsert_trading_limits(&row);
        (true, "已更新當日交易額度。".to_string())
    }

    async fn sync_punish_inner(&self, cancel: Option<&AtomicBool>) -> Result<usize, ShioajiError> {
        self.throttle(cancel).await?;
        let val = self.shioaji.regulatory_punish().await?;
        let codes = arr(&val, "code");
        let starts = arr(&val, "start_date");
        let ends = arr(&val, "end_date");
        let announced = arr(&val, "announced_date");
        let intervals = arr(&val, "interval");
        let unit_limits = arr(&val, "unit_limit");
        let total_limits = arr(&val, "total_limit");
        let descriptions = arr(&val, "description");

        let rows: Vec<PunishRow> = codes
            .iter()
            .enumerate()
            .map(|(i, c)| PunishRow {
                code: val_str(Some(c)).to_uppercase(),
                start_date: normalize_date_str(&val_str(starts.get(i))),
                end_date: normalize_date_str(&val_str(ends.get(i))),
                announced_date: normalize_date_str(&val_str(announced.get(i))),
                interval: val_str(intervals.get(i)),
                unit_limit: val_opt_f64(unit_limits.get(i)),
                total_limit: val_opt_f64(total_limits.get(i)),
                description: val_str(descriptions.get(i)),
            })
            .collect();
        self.storage
            .replace_regulatory_punish(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(rows.len())
    }

    async fn sync_notice_inner(&self, cancel: Option<&AtomicBool>) -> Result<usize, ShioajiError> {
        self.throttle(cancel).await?;
        let val = self.shioaji.regulatory_notice().await?;
        let codes = arr(&val, "code");
        let announced = arr(&val, "announced_date");
        let closes = arr(&val, "close");
        let reasons = arr(&val, "reason");

        let rows: Vec<NoticeRow> = codes
            .iter()
            .enumerate()
            .map(|(i, c)| NoticeRow {
                code: val_str(Some(c)).to_uppercase(),
                announced_date: normalize_date_str(&val_str(announced.get(i))),
                close: val_opt_f64(closes.get(i)),
                reason: val_str(reasons.get(i)),
            })
            .collect();
        self.storage
            .replace_regulatory_notice(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(rows.len())
    }

    async fn sync_index_components_inner(
        &self,
        index_code: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<(usize, usize), ShioajiError> {
        let norm_idx = index_code.trim().to_uppercase();
        let Some(contract) = self.shioaji.resolve_contract("TW", "IND", &norm_idx).await? else {
            return Ok((0, 0));
        };
        self.throttle(cancel).await?;
        let res = self.shioaji.index_components(&contract).await?;
        let calc_at = {
            let s = val_str(res.get("calculated_at"));
            if s.is_empty() {
                taipei_now_iso()
            } else {
                s
            }
        };

        let mut entries = Vec::new();
        for entry in arr(&res, "entries") {
            let e_code = val_str(entry.get("contract").and_then(|c| c.get("code"))).to_uppercase();
            if e_code.is_empty() {
                continue;
            }
            entries.push(IndexComponentRow {
                index_code: norm_idx.clone(),
                code: e_code,
                category: val_str(entry.get("category")),
                price: val_opt_f64(entry.get("price")),
                reference: val_opt_f64(entry.get("reference")),
                price_chg: val_opt_f64(entry.get("price_chg")),
                pct_chg: val_opt_f64(entry.get("pct_chg")),
                points: val_opt_f64(entry.get("points")),
                reference_weight_ppm: val_opt_i64(entry.get("reference_weight_ppm")),
                total_amount: val_opt_i64(entry.get("total_amount")),
                amount_share_bps: val_opt_i64(entry.get("amount_share_bps")),
                trading_status: val_str(entry.get("trading_status")),
                calculated_at: calc_at.clone(),
            });
        }

        let groups: Vec<IndexIndustryGroupRow> = arr(&res, "groups")
            .iter()
            .map(|grp| IndexIndustryGroupRow {
                index_code: norm_idx.clone(),
                category: val_str(grp.get("category")),
                name: val_str(grp.get("name")),
                item_count: val_opt_i64(grp.get("item_count")).unwrap_or(0),
                equal_weight_pct_chg: val_opt_f64(grp.get("equal_weight_pct_chg")),
                weighted_pct_chg: val_opt_f64(grp.get("weighted_pct_chg")),
                points: val_opt_f64(grp.get("points")),
                reference_weight_ppm: val_opt_i64(grp.get("reference_weight_ppm")),
                total_amount: val_opt_i64(grp.get("total_amount")),
                amount_share_bps: val_opt_i64(grp.get("amount_share_bps")),
                advance_count: val_opt_i64(grp.get("advance_count")).unwrap_or(0),
                decline_count: val_opt_i64(grp.get("decline_count")).unwrap_or(0),
                unchanged_count: val_opt_i64(grp.get("unchanged_count")).unwrap_or(0),
                breadth_bps: val_opt_i64(grp.get("breadth_bps")).unwrap_or(0),
                calculated_at: calc_at.clone(),
            })
            .collect();

        self.storage
            .replace_index_components(&norm_idx, &entries, &groups)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok((entries.len(), groups.len()))
    }

    async fn sync_daily_quotes_inner(
        &self,
        target_date: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<usize, ShioajiError> {
        self.check_quota_guard().await?;
        self.throttle(cancel).await?;
        let eff_date = if target_date.trim().is_empty() {
            taipei_today_str()
        } else {
            normalize_date_str(target_date)
        };
        let dq = self.shioaji.daily_quotes(&eff_date).await?;
        let dates = arr(&dq, "Date");
        let codes = arr(&dq, "Code");
        let opens = arr(&dq, "Open");
        let highs = arr(&dq, "High");
        let lows = arr(&dq, "Low");
        let closes = arr(&dq, "Close");
        let volumes = arr(&dq, "Volume");
        let txns = arr(&dq, "Transaction");
        let amounts = arr(&dq, "Amount");

        let rows: Vec<DailyQuoteRow> = codes
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let d_str = normalize_date_str(&val_str(dates.get(i)));
                DailyQuoteRow {
                    trade_date: if d_str.is_empty() {
                        eff_date.clone()
                    } else {
                        d_str
                    },
                    code: val_str(Some(c)).to_uppercase(),
                    open: val_opt_f64(opens.get(i)).unwrap_or(0.0),
                    high: val_opt_f64(highs.get(i)).unwrap_or(0.0),
                    low: val_opt_f64(lows.get(i)).unwrap_or(0.0),
                    close: val_opt_f64(closes.get(i)).unwrap_or(0.0),
                    volume: val_opt_i64(volumes.get(i)).unwrap_or(0),
                    transactions: val_opt_i64(txns.get(i)).unwrap_or(0),
                    amount: val_opt_i64(amounts.get(i)).unwrap_or(0),
                }
            })
            .collect();
        self.storage
            .upsert_daily_quotes(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(rows.len())
    }

    async fn sync_scanners_inner(
        &self,
        scanner_type: &str,
        date: &str,
        descending: bool,
        count: i64,
        cancel: Option<&AtomicBool>,
    ) -> Result<(String, usize), ShioajiError> {
        self.throttle(cancel).await?;
        let eff_date = if date.trim().is_empty() {
            taipei_today_str()
        } else {
            normalize_date_str(date)
        };
        let items = self
            .shioaji
            .scanner(scanner_type, &eff_date, descending, count)
            .await?;

        let mut trade_date = eff_date;
        let mut rows = Vec::with_capacity(items.len());
        for (pos, item) in items.iter().enumerate() {
            let item_date = normalize_date_str(&val_str(item.get("date")));
            let resolved_date = if item_date.is_empty() {
                trade_date.clone()
            } else {
                trade_date.clone_from(&item_date);
                item_date
            };
            let ts = val_opt_i64(item.get("ts"))
                .unwrap_or_else(|| parse_datetime_to_epoch_ns(&val_str(item.get("datetime"))));
            rows.push(ScannerSnapshotRow {
                scanner_type: scanner_type.to_string(),
                trade_date: resolved_date,
                rank_pos: i64::try_from(pos + 1).unwrap_or(1),
                code: val_str(item.get("code")).to_uppercase(),
                name: val_str(item.get("name")),
                ts,
                open: val_opt_f64(item.get("open")),
                high: val_opt_f64(item.get("high")),
                low: val_opt_f64(item.get("low")),
                close: val_opt_f64(item.get("close")),
                price_range: val_opt_f64(item.get("price_range")),
                change_price: val_opt_f64(item.get("change_price")),
                average_price: val_opt_f64(item.get("average_price")),
                total_volume: val_opt_i64(item.get("total_volume")),
                total_amount: val_opt_i64(item.get("total_amount")),
                yesterday_volume: val_opt_i64(item.get("yesterday_volume")),
                volume_ratio: val_opt_f64(item.get("volume_ratio")),
                bid_volumes: val_opt_i64(item.get("bid_volumes")),
                ask_volumes: val_opt_i64(item.get("ask_volumes")),
                rank_value: val_opt_f64(item.get("rank_value")),
            });
        }
        self.storage
            .replace_scanner_snapshot(scanner_type, &trade_date, &rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok((trade_date, rows.len()))
    }

    async fn sync_credit_inner(
        &self,
        codes: &[String],
        cancel: Option<&AtomicBool>,
    ) -> Result<(usize, usize), ShioajiError> {
        let mut clean: Vec<String> = codes
            .iter()
            .map(|c| c.trim().to_uppercase())
            .filter(|c| !c.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        clean.sort();
        if clean.is_empty() {
            return Ok((0, 0));
        }

        let mut contracts: Vec<SjContractRef> = Vec::new();
        for code in &clean {
            if let Ok(Some(c)) = self.shioaji.resolve_contract("TW", "STK", code).await {
                contracts.push(c);
            }
        }
        if contracts.is_empty() {
            return Ok((0, 0));
        }

        self.throttle(cancel).await?;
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
                    margin_unit: val_opt_i64(c.get("margin_unit")).unwrap_or(0),
                    short_unit: val_opt_i64(c.get("short_unit")).unwrap_or(0),
                    margin_loan_ratio: val_opt_i64(c.get("margin_loan_ratio")).unwrap_or(0),
                    short_margin_ratio: val_opt_i64(c.get("short_margin_ratio")).unwrap_or(0),
                })
            })
            .collect();
        self.storage
            .upsert_credit_enquires(&credit_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;

        self.throttle(cancel).await?;
        let raw_shorts = self.shioaji.short_stock_sources(&contracts).await?;
        let short_rows: Vec<ShortStockSourceRow> = raw_shorts
            .iter()
            .filter_map(|s| {
                let code = val_str(s.get("code")).to_uppercase();
                if code.is_empty() {
                    return None;
                }
                let ts = val_opt_i64(s.get("ts"))
                    .unwrap_or_else(|| parse_datetime_to_epoch_ns(&val_str(s.get("datetime"))));
                Some(ShortStockSourceRow {
                    code,
                    short_stock_source: val_opt_i64(s.get("short_stock_source")).unwrap_or(0),
                    ts,
                })
            })
            .collect();
        self.storage
            .upsert_short_stock_sources(&short_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;

        Ok((credit_rows.len(), short_rows.len()))
    }

    async fn sync_snapshots_inner(
        &self,
        targets: &[(String, String, String)],
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<MarketSnapshotRow>, ShioajiError> {
        let mut resolved: Vec<(String, String, SjContractRef)> = Vec::new();
        for (region, sec, code) in targets {
            let reg_u = region.trim().to_uppercase();
            let sec_u = sec.trim().to_uppercase();
            let code_u = code.trim().to_uppercase();
            if let Ok(Some(c)) = self.shioaji.resolve_contract(&reg_u, &sec_u, &code_u).await {
                resolved.push((reg_u, sec_u, c));
            }
        }

        let mut all_rows = Vec::new();
        for chunk in resolved.chunks(SNAPSHOT_BATCH_SIZE) {
            self.throttle(cancel).await?;
            let refs: Vec<SjContractRef> = chunk.iter().map(|(_, _, c)| c.clone()).collect();
            let snaps = self.shioaji.snapshots(&refs).await?;
            let meta_map: HashMap<String, (String, String)> = chunk
                .iter()
                .map(|(r, s, c)| (c.code.to_uppercase(), (r.clone(), s.clone())))
                .collect();

            for snap in snaps {
                let s_code = val_str(snap.get("code")).to_uppercase();
                let (reg_u, sec_u) = meta_map
                    .get(&s_code)
                    .cloned()
                    .unwrap_or_else(|| ("TW".to_string(), "STK".to_string()));
                all_rows.push(snapshot_value_to_row(&reg_u, &sec_u, &snap));
            }
        }
        self.storage
            .upsert_market_snapshots(&all_rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        Ok(all_rows)
    }

    async fn resolve_missing_contracts(
        &self,
        codes: &[String],
        cancel: &AtomicBool,
    ) -> Result<usize, ShioajiError> {
        let missing = self
            .storage
            .get_missing_contract_codes(codes)
            .unwrap_or_default();
        if missing.is_empty() {
            return Ok(0);
        }
        let mut catalog_rows = Vec::new();
        for code in missing {
            if cancel.load(Ordering::Relaxed) {
                return Err(ShioajiError::new("SYNC_CANCELLED", "同步已中止", 499));
            }
            if let Ok(Some(info)) = self.shioaji.contract_info("TW", "STK", &code).await {
                catalog_rows.push(contract_info_to_catalog_row("TW", "STK", &code, &info));
            }
        }
        let n = catalog_rows.len();
        if !catalog_rows.is_empty() {
            let _ = self.storage.upsert_contract_catalog(&catalog_rows);
        }
        Ok(n)
    }

    // ---------------- On-Demand Refresh Endpoints ----------------
    pub async fn refresh_trading_limits(&self) -> Value {
        let in_window = is_tw_trading_limits_window();
        let mut stale = true;
        let message;

        if in_window && self.shioaji.can_go_online() {
            let acc = self.shioaji.primary_stock_account().await.ok().flatten();
            let (ok, msg) = self.sync_trading_limits_inner(acc.as_ref(), None).await;
            let _ = self.record_usage().await;
            stale = !ok;
            message = msg;
        } else if !in_window {
            message = "交易額度僅於台股交易日 08:30-15:00 提供即時查詢，目前顯示最近一次快取。"
                .to_string();
        } else {
            message = "目前為離線模式，顯示最近一次快取。".to_string();
        }

        match self.storage.get_latest_trading_limits().ok().flatten() {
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
            Some(cached) => {
                let is_stale = stale || cached.snapshot_date != taipei_today_str();
                json!({
                    "snapshot_date": cached.snapshot_date,
                    "trading_limit": cached.trading_limit,
                    "trading_used": cached.trading_used,
                    "trading_available": cached.trading_available,
                    "margin_limit": cached.margin_limit,
                    "margin_used": cached.margin_used,
                    "margin_available": cached.margin_available,
                    "short_limit": cached.short_limit,
                    "short_used": cached.short_used,
                    "short_available": cached.short_available,
                    "updated_at": cached.updated_at,
                    "stale": is_stale,
                    "within_trading_hours": in_window,
                    "message": message,
                })
            }
        }
    }

    pub async fn refresh_snapshots(
        &self,
        targets: &[(String, String, String)],
    ) -> Result<Value, ShioajiError> {
        if !self.shioaji.can_go_online() {
            return Ok(json!({ "refreshed": 0, "offline": true, "items": [] }));
        }
        let rows = self.sync_snapshots_inner(targets, None).await?;
        let _ = self.record_usage().await;
        Ok(json!({
            "refreshed": rows.len(),
            "offline": false,
            "items": rows,
        }))
    }

    pub async fn refresh_contract_info(
        &self,
        region: &str,
        code: &str,
        security_type: &str,
    ) -> bool {
        if !self.shioaji.can_go_online() {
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
            if let Ok(Some(info)) = self.shioaji.contract_info(&reg_u, sec, &code_u).await {
                let row = contract_info_to_catalog_row(&reg_u, sec, &code_u, &info);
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
        self.reset_daily_if_needed();
        {
            let guard = self
                .daily_counters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.kbars_count >= INTRADAY_KBARS_DAILY_LIMIT {
                return Err(ShioajiError::rate_limit("kbars", INTRADAY_KBARS_DAILY_LIMIT));
            }
        }

        let today = taipei_today();
        let eff_end = if end.trim().is_empty() {
            today.format("%Y-%m-%d").to_string()
        } else {
            end.trim().to_string()
        };
        let eff_start = if start.trim().is_empty() {
            (today - ChronoDuration::days(30))
                .format("%Y-%m-%d")
                .to_string()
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

        self.check_quota_guard().await?;
        let contract = match self.shioaji.resolve_contract(&reg_u, &sec_u, &code_u).await? {
            Some(c) => c,
            None if sec_u == "STK" => match self.shioaji.resolve_contract(&reg_u, "IND", &code_u).await? {
                Some(c) => c,
                None => return Ok(0),
            },
            None => return Ok(0),
        };

        self.throttle(None).await?;
        let kb = self.shioaji.kbars(&contract, &eff_start, &eff_end).await?;
        {
            let mut guard = self
                .daily_counters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.kbars_count += 1;
        }

        let dt_list = arr(&kb, "datetime");
        let ts_list = arr(&kb, "ts");
        let opens = arr(&kb, "Open");
        let highs = arr(&kb, "High");
        let lows = arr(&kb, "Low");
        let closes = arr(&kb, "Close");
        let volumes = arr(&kb, "Volume");
        let amounts = arr(&kb, "Amount");
        let sessions = arr(&kb, "Session");

        let count = dt_list.len().max(ts_list.len());
        let mut rows = Vec::with_capacity(count);
        for i in 0..count {
            let ts_val = ts_list
                .get(i)
                .and_then(|v| val_opt_i64(Some(v)))
                .unwrap_or_else(|| parse_datetime_to_epoch_ns(&val_str(dt_list.get(i))));
            rows.push(KBarRow {
                region: reg_u.clone(),
                code: code_u.clone(),
                ts: ts_val,
                open: val_opt_f64(opens.get(i)).unwrap_or(0.0),
                high: val_opt_f64(highs.get(i)).unwrap_or(0.0),
                low: val_opt_f64(lows.get(i)).unwrap_or(0.0),
                close: val_opt_f64(closes.get(i)).unwrap_or(0.0),
                volume: val_opt_i64(volumes.get(i)).unwrap_or(0),
                amount: val_opt_f64(amounts.get(i)).unwrap_or(0.0),
                session: val_opt_i64(sessions.get(i)).unwrap_or(0),
            });
        }
        self.storage
            .upsert_kbars(&rows)
            .map_err(|e| ShioajiError::new("STORAGE_ERROR", e.to_string(), 500))?;
        let _ = self.record_usage().await;
        Ok(rows.len())
    }

    pub async fn fetch_ticks(
        &self,
        region: &str,
        code: &str,
        date: &str,
        last_cnt: Option<i64>,
        time_start: &str,
        time_end: &str,
    ) -> Result<Value, ShioajiError> {
        self.reset_daily_if_needed();
        let reg_u = region.trim().to_uppercase();
        let code_u = code.trim().to_uppercase();
        let eff_date = if date.trim().is_empty() {
            taipei_today_str()
        } else {
            date.trim().to_string()
        };

        let remaining = {
            let guard = self
                .daily_counters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            INTRADAY_TICKS_DAILY_LIMIT.saturating_sub(guard.ticks_count)
        };

        if !self.shioaji.can_go_online() {
            return Ok(json!({
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": true,
                "remaining_daily_quota": remaining,
                "items": [],
            }));
        }
        if remaining == 0 {
            return Err(ShioajiError::rate_limit("ticks", INTRADAY_TICKS_DAILY_LIMIT));
        }

        self.check_quota_guard().await?;
        let Some(contract) = self.shioaji.resolve_contract(&reg_u, "STK", &code_u).await? else {
            return Ok(json!({
                "region": reg_u,
                "code": code_u,
                "date": eff_date,
                "offline": false,
                "remaining_daily_quota": remaining,
                "items": [],
            }));
        };

        self.throttle(None).await?;
        let ticks = self
            .shioaji
            .ticks(&contract, &eff_date, last_cnt, time_start, time_end)
            .await?;
        let new_remaining = {
            let mut guard = self
                .daily_counters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.ticks_count += 1;
            INTRADAY_TICKS_DAILY_LIMIT.saturating_sub(guard.ticks_count)
        };
        let _ = self.record_usage().await;

        let ts_list = arr(&ticks, "ts");
        let dt_list = arr(&ticks, "datetime");
        let closes = arr(&ticks, "close");
        let volumes = arr(&ticks, "volume");
        let bids = arr(&ticks, "bid_price");
        let bid_vols = arr(&ticks, "bid_volume");
        let asks = arr(&ticks, "ask_price");
        let ask_vols = arr(&ticks, "ask_volume");
        let tick_types = arr(&ticks, "tick_type");

        let count = ts_list.len().max(dt_list.len()).min(5000);
        let mut items = Vec::with_capacity(count);
        for i in 0..count {
            let ts_val = ts_list
                .get(i)
                .and_then(|v| val_opt_i64(Some(v)))
                .unwrap_or_else(|| parse_datetime_to_epoch_ns(&val_str(dt_list.get(i))));
            items.push(json!({
                "ts": ts_val,
                "time": val_str(dt_list.get(i)),
                "close": val_opt_f64(closes.get(i)).unwrap_or(0.0),
                "volume": val_opt_i64(volumes.get(i)).unwrap_or(0),
                "bid_price": val_opt_f64(bids.get(i)),
                "bid_volume": val_opt_i64(bid_vols.get(i)),
                "ask_price": val_opt_f64(asks.get(i)),
                "ask_volume": val_opt_i64(ask_vols.get(i)),
                "tick_type": val_opt_i64(tick_types.get(i)).unwrap_or(0),
            }));
        }

        Ok(json!({
            "region": reg_u,
            "code": code_u,
            "date": eff_date,
            "offline": false,
            "remaining_daily_quota": new_remaining,
            "items": items,
        }))
    }

    pub async fn refresh_index_components(
        &self,
        index_code: &str,
    ) -> Result<(usize, usize), ShioajiError> {
        let res = self.sync_index_components_inner(index_code, None).await?;
        let _ = self.record_usage().await;
        Ok(res)
    }

    pub async fn refresh_scanners(
        &self,
        scanner_type: &str,
        date: &str,
        descending: bool,
        count: i64,
    ) -> Result<(String, usize), ShioajiError> {
        let res = self
            .sync_scanners_inner(scanner_type, date, descending, count, None)
            .await?;
        let _ = self.record_usage().await;
        Ok(res)
    }

    pub async fn refresh_daily_quotes(&self, date: &str) -> Result<usize, ShioajiError> {
        let cnt = self.sync_daily_quotes_inner(date, None).await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_punish(&self) -> Result<usize, ShioajiError> {
        let cnt = self.sync_punish_inner(None).await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_notice(&self) -> Result<usize, ShioajiError> {
        let cnt = self.sync_notice_inner(None).await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }

    pub async fn refresh_credit(&self, codes: &[String]) -> Result<(usize, usize), ShioajiError> {
        let res = self.sync_credit_inner(codes, None).await?;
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
            (today - ChronoDuration::days(DEFAULT_SYNC_LOOKBACK_DAYS))
                .format("%Y-%m-%d")
                .to_string()
        } else {
            begin_date.trim().to_string()
        };
        let acc = self.shioaji.primary_stock_account().await?;
        let a = require_signed(acc.as_ref())?;
        let (cnt, _) = self
            .sync_profit_loss_summary_inner(a, &eff_begin, &eff_end, None)
            .await?;
        let _ = self.record_usage().await;
        Ok(cnt)
    }
}

fn require_signed(acc: Option<&SjAccount>) -> Result<&SjAccount, ShioajiError> {
    match acc {
        Some(a) if a.signed => Ok(a),
        _ => Err(ShioajiError::unsigned_account()),
    }
}

fn arr(v: &Value, key: &str) -> Vec<Value> {
    v.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn contract_info_to_catalog_row(
    region: &str,
    security_type: &str,
    code: &str,
    info: &Value,
) -> ContractCatalogRow {
    let default_currency = if region.eq_ignore_ascii_case("TW") {
        "TWD"
    } else {
        "USD"
    };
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
        reference: val_opt_f64(info.get("reference")),
        limit_up: val_opt_f64(info.get("limit_up")),
        limit_down: val_opt_f64(info.get("limit_down")),
        day_trade: val_str(info.get("day_trade")),
        margin_loan_ratio: val_opt_f64(info.get("margin_loan_ratio")),
        short_margin_ratio: val_opt_f64(info.get("short_margin_ratio")),
        margin_shortable: i64::from(
            info.get("margin_shortable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        sbl_shortable: i64::from(
            info.get("sbl_shortable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        disposition_level: val_opt_i64(info.get("disposition_level")).unwrap_or(0),
        attention_flag: i64::from(
            info.get("attention_flag")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        etf_constituent: i64::from(
            info.get("etf_constituent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        trading_suspended: i64::from(
            info.get("trading_suspended")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        industry_l1: val_str(info.get("industry_l1")),
        industry_l2: val_str(info.get("industry_l2")),
        fund_category: val_str(info.get("fund_category")),
        fund_sponsor: val_str(info.get("fund_sponsor")),
        expense_ratio: val_opt_f64(info.get("expense_ratio")),
        dividend_frequency: val_str(info.get("dividend_frequency")),
        update_date: normalize_date_str(&val_str(info.get("update_date"))),
    }
}

fn snapshot_value_to_row(region: &str, security_type: &str, snap: &Value) -> MarketSnapshotRow {
    let ts = val_opt_i64(snap.get("ts"))
        .unwrap_or_else(|| parse_datetime_to_epoch_ns(&val_str(snap.get("datetime"))));
    MarketSnapshotRow {
        region: region.to_uppercase(),
        security_type: security_type.to_uppercase(),
        code: val_str(snap.get("code")).to_uppercase(),
        exchange: val_str(snap.get("exchange")),
        ts,
        trade_date: normalize_date_str(&val_str(snap.get("trade_date"))),
        session: val_str(snap.get("session")),
        open: val_opt_f64(snap.get("open")),
        high: val_opt_f64(snap.get("high")),
        low: val_opt_f64(snap.get("low")),
        close: val_opt_f64(snap.get("close")),
        reference: val_opt_f64(snap.get("reference")),
        change_price: val_opt_f64(snap.get("change_price")),
        change_rate: val_opt_f64(snap.get("change_rate")),
        change_type: val_str(snap.get("change_type")),
        average_price: val_opt_f64(snap.get("average_price")),
        volume: val_opt_i64(snap.get("volume")),
        total_volume: val_opt_i64(snap.get("total_volume")),
        amount: val_opt_f64(snap.get("amount")),
        total_amount: val_opt_f64(snap.get("total_amount")),
        yesterday_volume: val_opt_f64(snap.get("yesterday_volume")),
        volume_ratio: val_opt_f64(snap.get("volume_ratio")),
        buy_price: val_opt_f64(snap.get("buy_price")),
        buy_volume: val_opt_f64(snap.get("buy_volume")),
        sell_price: val_opt_f64(snap.get("sell_price")),
        sell_volume: val_opt_f64(snap.get("sell_volume")),
        ext_close: val_opt_f64(snap.get("ext_close")),
        ext_high: val_opt_f64(snap.get("ext_high")),
        ext_low: val_opt_f64(snap.get("ext_low")),
    }
}
