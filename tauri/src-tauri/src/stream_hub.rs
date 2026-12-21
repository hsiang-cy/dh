//! Zero-quota SSE real-time market data streaming hub (max 200 subscriptions).
//!
//! Forwards live market events from `shioaji.exe` (`/api/v1/stream/data`) when online,
//! and emits clean `connected` / `status` keepalive frames when offline.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::config::taipei_now_iso;
use crate::shioaji::{val_opt_f64, val_opt_i64, val_str, ShioajiClient, SjContractRef};
use crate::storage::{Storage, StreamSignalRow};

pub const MAX_ACTIVE_SUBSCRIPTIONS: usize = 200;

#[derive(Debug, Clone, Deserialize)]
pub struct StreamTarget {
    pub code: String,
    #[serde(default = "default_tw")]
    pub region: String,
    #[serde(default = "default_stk")]
    pub security_type: String,
}

fn default_tw() -> String {
    "TW".to_string()
}

fn default_stk() -> String {
    "STK".to_string()
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StreamSubscriptionRequest {
    #[serde(default)]
    pub ticks: Vec<StreamTarget>,
    #[serde(default)]
    pub bidasks: Vec<StreamTarget>,
    #[serde(default)]
    pub odd_lots: Vec<StreamTarget>,
    #[serde(default)]
    pub kbars: Vec<StreamTarget>,
    #[serde(default)]
    pub index_streams: bool,
    #[serde(default = "default_index_codes")]
    pub index_codes: Vec<String>,
    #[serde(default)]
    pub scanner_signals: Vec<String>,
    #[serde(default = "default_scanner_exchanges")]
    pub scanner_exchanges: Vec<String>,
}

fn default_index_codes() -> Vec<String> {
    vec!["IX0001".to_string()]
}

fn default_scanner_exchanges() -> Vec<String> {
    vec!["TSE".to_string(), "OTC".to_string()]
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct ContractSubKey {
    pub kind: String,
    pub region: String,
    pub security_type: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct ScannerSubKey {
    pub scanner: String,
    pub exchange: String,
}

#[derive(Debug, Clone)]
pub struct StreamBroadcastEvent {
    pub event: String,
    pub data: Value,
}

struct StreamStateInner {
    connected: bool,
    contract_subs: HashMap<ContractSubKey, SjContractRef>,
    scanner_subs: HashSet<ScannerSubKey>,
    adhoc_refs: HashMap<ContractSubKey, usize>,
    upstream_task: Option<JoinHandle<()>>,
}

/// Manages zero-quota real-time quote subscriptions and SSE fan-out to frontend clients.
#[derive(Clone)]
pub struct StreamHub {
    storage: Storage,
    shioaji: ShioajiClient,
    inner: Arc<Mutex<StreamStateInner>>,
    tx: broadcast::Sender<StreamBroadcastEvent>,
}

impl StreamHub {
    pub fn new(storage: Storage, shioaji: ShioajiClient) -> Self {
        let (tx, _rx) = broadcast::channel(512);
        Self {
            storage,
            shioaji,
            inner: Arc::new(Mutex::new(StreamStateInner {
                connected: false,
                contract_subs: HashMap::new(),
                scanner_subs: HashSet::new(),
                adhoc_refs: HashMap::new(),
                upstream_task: None,
            })),
            tx,
        }
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, StreamStateInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn is_connected(&self) -> bool {
        self.lock_inner().connected
    }

    pub fn active_subscription_count(&self) -> usize {
        let guard = self.lock_inner();
        guard.contract_subs.len() + guard.scanner_subs.len()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<StreamBroadcastEvent> {
        self.tx.subscribe()
    }

    pub fn get_state(&self) -> Value {
        let guard = self.lock_inner();
        let mut contracts: Vec<ContractSubKey> = guard.contract_subs.keys().cloned().collect();
        contracts.sort();
        let mut scanners: Vec<ScannerSubKey> = guard.scanner_subs.iter().cloned().collect();
        scanners.sort();
        let active_count = contracts.len() + scanners.len();
        json!({
            "connected": guard.connected,
            "offline_mode": self.shioaji.is_offline_mode(),
            "active_count": active_count,
            "active_subscriptions": active_count,
            "max_subscriptions": MAX_ACTIVE_SUBSCRIPTIONS,
            "contracts": contracts,
            "scanners": scanners,
        })
    }

    pub async fn apply_subscriptions(
        &self,
        req: &StreamSubscriptionRequest,
    ) -> Result<Value, String> {
        let (desired_contracts, desired_scanners) = build_desired_sets(req);
        let total = desired_contracts.len() + desired_scanners.len();
        if total > MAX_ACTIVE_SUBSCRIPTIONS {
            return Err(format!(
                "即時訂閱總數不可超過 {MAX_ACTIVE_SUBSCRIPTIONS} 個（本次請求 {total} 個）。"
            ));
        }

        if total == 0 {
            self.unsubscribe_all().await;
            return Ok(self.get_state());
        }

        if !self.shioaji.can_go_online() {
            let mut state = self.get_state();
            if let Some(obj) = state.as_object_mut() {
                obj.insert(
                    "warning".to_string(),
                    Value::String(
                        "目前為離線模式（未設定 Shioaji 唯讀金鑰或找不到 shioaji.exe），無法啟動即時訂閱。"
                            .to_string(),
                    ),
                );
            }
            return Ok(state);
        }

        // Ensure shioaji.exe server is up.
        if let Err(err) = self.shioaji.ensure_started().await {
            let mut state = self.get_state();
            if let Some(obj) = state.as_object_mut() {
                obj.insert(
                    "warning".to_string(),
                    Value::String(format!("無法啟動即時串流：{}", err.message)),
                );
            }
            return Ok(state);
        }

        // Compute diffs outside the lock before doing async HTTP calls.
        let (to_unsub_contracts, to_sub_contracts, to_sub_scanners, to_remove_scanners) = {
            let guard = self.lock_inner();
            let unsub_c: Vec<(ContractSubKey, SjContractRef)> = guard
                .contract_subs
                .iter()
                .filter(|(k, _)| {
                    !desired_contracts.contains(*k)
                        && guard.adhoc_refs.get(*k).copied().unwrap_or(0) == 0
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let sub_c: Vec<ContractSubKey> = desired_contracts
                .iter()
                .filter(|k| !guard.contract_subs.contains_key(*k))
                .cloned()
                .collect();
            let rem_s: Vec<ScannerSubKey> = guard
                .scanner_subs
                .iter()
                .filter(|k| !desired_scanners.contains(*k))
                .cloned()
                .collect();
            let sub_s: Vec<ScannerSubKey> = desired_scanners
                .iter()
                .filter(|k| !guard.scanner_subs.contains(*k))
                .cloned()
                .collect();
            (unsub_c, sub_c, sub_s, rem_s)
        };

        for (key, contract) in to_unsub_contracts {
            self.unsubscribe_one(&key, &contract).await;
            self.lock_inner().contract_subs.remove(&key);
        }
        for key in to_sub_contracts {
            if let Some(contract) = self.subscribe_one(&key).await {
                self.lock_inner().contract_subs.insert(key, contract);
            }
        }
        for s_key in to_remove_scanners {
            self.lock_inner().scanner_subs.remove(&s_key);
        }
        for s_key in to_sub_scanners {
            if self
                .shioaji
                .stream_subscribe_scanner(&s_key.scanner, &s_key.exchange)
                .await
                .is_ok()
            {
                self.lock_inner().scanner_subs.insert(s_key);
            }
        }

        self.ensure_upstream_reader().await;
        Ok(self.get_state())
    }

    pub async fn acquire_adhoc_quotes(
        &self,
        codes: &[String],
        region: &str,
        security_type: &str,
        quote_type: &str,
        intraday_odd: bool,
    ) -> Vec<ContractSubKey> {
        if codes.is_empty() || !self.shioaji.can_go_online() {
            return Vec::new();
        }
        let kind = if intraday_odd {
            "odd_tick".to_string()
        } else {
            match quote_type.to_lowercase().as_str() {
                "bidask" => "bidask".to_string(),
                "odd_tick" => "odd_tick".to_string(),
                "kbar" => "kbar".to_string(),
                _ => "tick".to_string(),
            }
        };

        let mut acquired = Vec::new();
        for code in codes {
            let norm = code.trim().to_uppercase();
            if norm.is_empty() {
                continue;
            }
            let key = ContractSubKey {
                kind: kind.clone(),
                region: region.trim().to_uppercase(),
                security_type: security_type.trim().to_uppercase(),
                code: norm,
            };
            let already_present = {
                let guard = self.lock_inner();
                if guard.contract_subs.contains_key(&key) {
                    true
                } else if guard.contract_subs.len() + guard.scanner_subs.len()
                    >= MAX_ACTIVE_SUBSCRIPTIONS
                {
                    break;
                } else {
                    false
                }
            };
            if already_present {
                let mut guard = self.lock_inner();
                *guard.adhoc_refs.entry(key.clone()).or_insert(0) += 1;
                acquired.push(key);
            } else if let Some(contract) = self.subscribe_one(&key).await {
                let mut guard = self.lock_inner();
                guard.contract_subs.insert(key.clone(), contract);
                *guard.adhoc_refs.entry(key.clone()).or_insert(0) += 1;
                acquired.push(key);
            }
        }
        if !acquired.is_empty() {
            self.ensure_upstream_reader().await;
        }
        acquired
    }

    pub async fn release_adhoc_quotes(&self, keys: &[ContractSubKey]) {
        if keys.is_empty() {
            return;
        }
        let mut to_unsub = Vec::new();
        {
            let mut guard = self.lock_inner();
            for key in keys {
                let remaining = guard
                    .adhoc_refs
                    .get(key)
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(1);
                if remaining == 0 {
                    guard.adhoc_refs.remove(key);
                    if let Some(contract) = guard.contract_subs.remove(key) {
                        to_unsub.push((key.clone(), contract));
                    }
                } else {
                    guard.adhoc_refs.insert(key.clone(), remaining);
                }
            }
        }
        for (key, contract) in to_unsub {
            self.unsubscribe_one(&key, &contract).await;
        }
    }

    pub async fn unsubscribe_all(&self) {
        let to_unsub: Vec<(ContractSubKey, SjContractRef)> = {
            let mut guard = self.lock_inner();
            guard.scanner_subs.clear();
            guard.adhoc_refs.clear();
            guard.contract_subs.drain().collect()
        };
        for (key, contract) in to_unsub {
            self.unsubscribe_one(&key, &contract).await;
        }
    }

    pub fn shutdown(&self) {
        let mut guard = self.lock_inner();
        if let Some(handle) = guard.upstream_task.take() {
            handle.abort();
        }
        guard.connected = false;
        guard.contract_subs.clear();
        guard.scanner_subs.clear();
        guard.adhoc_refs.clear();
    }

    async fn subscribe_one(&self, key: &ContractSubKey) -> Option<SjContractRef> {
        let contract = self
            .shioaji
            .resolve_contract(&key.region, &key.security_type, &key.code)
            .await
            .ok()??;
        let ok = match key.kind.as_str() {
            "tick" => self
                .shioaji
                .stream_subscribe_quote(&contract, "Tick", false)
                .await
                .is_ok(),
            "odd_tick" => self
                .shioaji
                .stream_subscribe_quote(&contract, "Tick", true)
                .await
                .is_ok(),
            "bidask" => self
                .shioaji
                .stream_subscribe_quote(&contract, "BidAsk", false)
                .await
                .is_ok(),
            "kbar" => self
                .shioaji
                .stream_subscribe_kbars(std::slice::from_ref(&contract))
                .await
                .is_ok(),
            "calc_index" => self
                .shioaji
                .stream_subscribe_calculated_index(&contract)
                .await
                .is_ok(),
            "index_contrib" | "industry_contrib" => self
                .shioaji
                .stream_subscribe_index_contribution(&contract)
                .await
                .is_ok(),
            _ => false,
        };
        ok.then_some(contract)
    }

    async fn unsubscribe_one(&self, key: &ContractSubKey, contract: &SjContractRef) {
        let _ = match key.kind.as_str() {
            "tick" => {
                self.shioaji
                    .stream_unsubscribe_quote(contract, "Tick", false)
                    .await
            }
            "odd_tick" => {
                self.shioaji
                    .stream_unsubscribe_quote(contract, "Tick", true)
                    .await
            }
            "bidask" => {
                self.shioaji
                    .stream_unsubscribe_quote(contract, "BidAsk", false)
                    .await
            }
            _ => Ok(Value::Null),
        };
    }

    async fn ensure_upstream_reader(&self) {
        {
            let guard = self.lock_inner();
            if guard
                .upstream_task
                .as_ref()
                .is_some_and(|h| !h.is_finished())
            {
                return;
            }
        }
        let Ok(url) = self.shioaji.stream_data_url().await else {
            return;
        };
        let hub = self.clone();
        let handle = tokio::spawn(async move {
            hub.run_upstream_sse_loop(url).await;
        });
        let mut guard = self.lock_inner();
        guard.connected = true;
        guard.upstream_task = Some(handle);
    }

    async fn run_upstream_sse_loop(&self, url: String) {
        let Ok(resp) = reqwest::Client::new().get(&url).send().await else {
            self.lock_inner().connected = false;
            let _ = self.tx.send(StreamBroadcastEvent {
                event: "status".to_string(),
                data: json!({ "connected": false, "message": "Shioaji 串流連線中斷" }),
            });
            return;
        };

        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
        let mut cur_event = String::from("message");
        let mut cur_data = String::new();

        while let Some(chunk_res) = stream.next().await {
            let Ok(bytes) = chunk_res else {
                break;
            };
            buffer.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].trim_end_matches('\r').to_string();
                buffer.drain(..=pos);

                if line.is_empty() {
                    if !cur_data.is_empty() {
                        self.handle_upstream_frame(&cur_event, &cur_data);
                        cur_data.clear();
                    }
                    cur_event = "message".to_string();
                } else if let Some(ev) = line.strip_prefix("event:") {
                    cur_event = ev.trim().to_string();
                } else if let Some(d) = line.strip_prefix("data:") {
                    if !cur_data.is_empty() {
                        cur_data.push('\n');
                    }
                    cur_data.push_str(d.trim_start());
                }
            }
        }

        self.lock_inner().connected = false;
        let _ = self.tx.send(StreamBroadcastEvent {
            event: "status".to_string(),
            data: json!({ "connected": false, "message": "Shioaji 串流連線已關閉" }),
        });
    }

    fn handle_upstream_frame(&self, raw_event: &str, raw_data: &str) {
        let payload: Value =
            serde_json::from_str(raw_data).unwrap_or_else(|_| json!({ "raw": raw_data }));
        let event_type = normalize_stream_event_type(raw_event, &payload);

        if event_type == "scanner_signal" {
            let row = StreamSignalRow {
                received_at: taipei_now_iso(),
                scanner_id: {
                    let s = val_str(payload.get("scanner_id").or_else(|| payload.get("scanner")));
                    if s.is_empty() {
                        "signal".to_string()
                    } else {
                        s
                    }
                },
                exchange: val_str(payload.get("exchange")),
                code: val_str(payload.get("code")),
                close: val_opt_f64(payload.get("close")),
                pct_chg: val_opt_f64(payload.get("pct_chg")),
                volume: val_opt_i64(payload.get("volume")),
                extra_json: payload.to_string(),
            };
            let _ = self.storage.append_stream_signal(&row, 1000);
        }

        let _ = self.tx.send(StreamBroadcastEvent {
            event: event_type,
            data: payload,
        });
    }
}

fn build_desired_sets(
    req: &StreamSubscriptionRequest,
) -> (HashSet<ContractSubKey>, HashSet<ScannerSubKey>) {
    let mut contracts = HashSet::new();
    for t in &req.ticks {
        contracts.insert(ContractSubKey {
            kind: "tick".to_string(),
            region: t.region.trim().to_uppercase(),
            security_type: t.security_type.trim().to_uppercase(),
            code: t.code.trim().to_uppercase(),
        });
    }
    for t in &req.bidasks {
        contracts.insert(ContractSubKey {
            kind: "bidask".to_string(),
            region: t.region.trim().to_uppercase(),
            security_type: t.security_type.trim().to_uppercase(),
            code: t.code.trim().to_uppercase(),
        });
    }
    for t in &req.odd_lots {
        contracts.insert(ContractSubKey {
            kind: "odd_tick".to_string(),
            region: "TW".to_string(),
            security_type: "STK".to_string(),
            code: t.code.trim().to_uppercase(),
        });
    }
    for t in &req.kbars {
        contracts.insert(ContractSubKey {
            kind: "kbar".to_string(),
            region: t.region.trim().to_uppercase(),
            security_type: t.security_type.trim().to_uppercase(),
            code: t.code.trim().to_uppercase(),
        });
    }
    if req.index_streams {
        let codes = if req.index_codes.is_empty() {
            vec!["IX0001".to_string()]
        } else {
            req.index_codes.clone()
        };
        for idx_code in codes {
            let norm = idx_code.trim().to_uppercase();
            for kind in ["calc_index", "index_contrib", "industry_contrib"] {
                contracts.insert(ContractSubKey {
                    kind: kind.to_string(),
                    region: "TW".to_string(),
                    security_type: "IND".to_string(),
                    code: norm.clone(),
                });
            }
        }
    }

    let exchanges = if req.scanner_exchanges.is_empty() {
        vec!["TSE".to_string()]
    } else {
        req.scanner_exchanges.clone()
    };
    let mut scanners = HashSet::new();
    for sc in &req.scanner_signals {
        let sc_norm = sc.trim().to_lowercase();
        if sc_norm.is_empty() {
            continue;
        }
        for ex in &exchanges {
            scanners.insert(ScannerSubKey {
                scanner: sc_norm.clone(),
                exchange: ex.trim().to_uppercase(),
            });
        }
    }

    (contracts, scanners)
}

fn normalize_stream_event_type(raw_event: &str, payload: &Value) -> String {
    let lower = raw_event.trim().to_lowercase();
    if matches!(
        lower.as_str(),
        "tick"
            | "bidask"
            | "odd_tick"
            | "kbar_1m"
            | "us_tick"
            | "us_halt"
            | "calc_index"
            | "index_contrib"
            | "industry_contrib"
            | "scanner_signal"
            | "status"
    ) {
        return lower;
    }
    if payload
        .get("intraday_odd")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return "odd_tick".to_string();
    }
    if payload
        .get("region")
        .and_then(Value::as_str)
        .is_some_and(|r| r.eq_ignore_ascii_case("US"))
    {
        return "us_tick".to_string();
    }
    if payload.get("bid_price").is_some() && payload.get("ask_price").is_some() {
        return "bidask".to_string();
    }
    if payload.get("scanner_id").is_some() || payload.get("scanner").is_some() {
        return "scanner_signal".to_string();
    }
    if payload.get("close").is_some() && payload.get("code").is_some() {
        return "tick".to_string();
    }
    "message".to_string()
}
