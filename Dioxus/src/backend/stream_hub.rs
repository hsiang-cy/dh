//! Zero-quota real-time SSE market stream hub (strict cap: <= 200 active subscriptions).
//!
//! Relays market quotes and scanner signals from `shioaji.exe server` `/api/v1/stream/data`
//! when online, or cleanly serves `connected`/`status`/`heartbeat` frames when offline.

use crate::backend::shioaji::ReadOnlyShioajiClient;
use crate::backend::storage::{Storage, StreamSignalRow};
use crate::backend::taipei_iso_now;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const MAX_ACTIVE_SUBSCRIPTIONS: usize = 200;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StreamTargetReq {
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

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StreamSubscriptionReq {
    #[serde(default)]
    pub ticks: Vec<StreamTargetReq>,
    #[serde(default)]
    pub bidasks: Vec<StreamTargetReq>,
    #[serde(default)]
    pub odd_lots: Vec<StreamTargetReq>,
    #[serde(default)]
    pub kbars: Vec<StreamTargetReq>,
    #[serde(default)]
    pub index_streams: bool,
    #[serde(default)]
    pub index_codes: Vec<String>,
    #[serde(default)]
    pub scanner_signals: Vec<String>,
    #[serde(default)]
    pub scanner_exchanges: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContractSubKey {
    pub kind: String,
    pub region: String,
    pub security_type: String,
    pub code: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScannerSubKey {
    pub scanner_name: String,
    pub exchange: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct StreamEvent {
    pub event: String,
    pub data: Value,
}

struct HubInner {
    connected: bool,
    contract_subs: BTreeMap<ContractSubKey, Value>,
    scanner_subs: BTreeSet<ScannerSubKey>,
    relay_running: bool,
}

#[derive(Clone)]
pub struct QuoteStreamHub {
    storage: Storage,
    shioaji: Arc<ReadOnlyShioajiClient>,
    inner: Arc<Mutex<HubInner>>,
    tx: broadcast::Sender<StreamEvent>,
    relay_stop: Arc<AtomicBool>,
}

impl QuoteStreamHub {
    pub fn new(storage: Storage, shioaji: Arc<ReadOnlyShioajiClient>) -> Self {
        let (tx, _) = broadcast::channel(512);
        Self {
            storage,
            shioaji,
            inner: Arc::new(Mutex::new(HubInner {
                connected: false,
                contract_subs: BTreeMap::new(),
                scanner_subs: BTreeSet::new(),
                relay_running: false,
            })),
            tx,
            relay_stop: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .connected
    }

    pub fn active_subscription_count(&self) -> usize {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.contract_subs.len() + g.scanner_subs.len()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<StreamEvent> {
        self.tx.subscribe()
    }

    pub fn get_state(&self) -> Value {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let contracts: Vec<Value> = g
            .contract_subs
            .keys()
            .map(|k| {
                json!({
                    "kind": k.kind,
                    "region": k.region,
                    "security_type": k.security_type,
                    "code": k.code,
                })
            })
            .collect();
        let scanners: Vec<Value> = g
            .scanner_subs
            .iter()
            .map(|k| json!({ "scanner": k.scanner_name, "exchange": k.exchange }))
            .collect();
        json!({
            "connected": g.connected,
            "offline_mode": !self.shioaji.is_online_capable(),
            "active_count": g.contract_subs.len() + g.scanner_subs.len(),
            "max_subscriptions": MAX_ACTIVE_SUBSCRIPTIONS,
            "contracts": contracts,
            "scanners": scanners,
        })
    }

    pub async fn apply_subscriptions(
        &self,
        req: &StreamSubscriptionReq,
    ) -> Result<Value, (u16, String)> {
        let (desired_contracts, desired_scanners) = build_desired_sets(req);
        let total = desired_contracts.len() + desired_scanners.len();
        if total > MAX_ACTIVE_SUBSCRIPTIONS {
            return Err((
                400,
                format!(
                    "即時訂閱總數不可超過 {MAX_ACTIVE_SUBSCRIPTIONS} 個（本次請求 {total} 個）。"
                ),
            ));
        }

        if total == 0 {
            self.unsubscribe_all().await;
            return Ok(self.get_state());
        }

        if !self.shioaji.is_online_capable() {
            let mut state = self.get_state();
            if let Some(obj) = state.as_object_mut() {
                obj.insert(
                    "warning".to_string(),
                    json!("目前為離線模式（未設定 Shioaji 唯讀金鑰或缺少 shioaji.exe），無法啟動即時訂閱。"),
                );
            }
            let _ = self.tx.send(StreamEvent {
                event: "status".to_string(),
                data: json!({
                    "connected": false,
                    "offline_mode": true,
                    "message": "離線待命（尚未連線 Shioaji 即時行情）",
                }),
            });
            return Ok(state);
        }

        let base_url = match self.shioaji.ensure_server_url().await {
            Ok(u) => u,
            Err(e) => {
                let mut state = self.get_state();
                if let Some(obj) = state.as_object_mut() {
                    obj.insert("warning".to_string(), json!(e.message));
                }
                return Ok(state);
            }
        };

        // Reconcile contracts
        let existing_keys: Vec<(ContractSubKey, Value)> = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.contract_subs
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };

        for (old_k, old_c) in existing_keys {
            if !desired_contracts.contains(&old_k) {
                self.unsubscribe_one(&old_k, &old_c).await;
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.contract_subs.remove(&old_k);
            }
        }

        let mut kbar_contracts = Vec::new();
        for key in &desired_contracts {
            let already = self
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contract_subs
                .contains_key(key);
            if already {
                continue;
            }
            if let Ok(Some(contract)) = self
                .shioaji
                .get_contract(&key.code, &key.region, &key.security_type)
                .await
            {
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
                    "kbar" => {
                        kbar_contracts.push(contract.clone());
                        true
                    }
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
                if ok {
                    let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    g.contract_subs.insert(key.clone(), contract);
                }
            }
        }
        if !kbar_contracts.is_empty() {
            let _ = self.shioaji.stream_subscribe_kbars(&kbar_contracts).await;
        }

        // Reconcile scanners
        for sc in &desired_scanners {
            let already = self
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .scanner_subs
                .contains(sc);
            if already {
                continue;
            }
            if let Some(wire) = scanner_name_to_wire(&sc.scanner_name) {
                if self
                    .shioaji
                    .stream_subscribe_scanner(&wire, &sc.exchange)
                    .await
                    .is_ok()
                {
                    let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    g.scanner_subs.insert(sc.clone());
                }
            }
        }

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.connected = true;
        }
        self.ensure_relay_running(base_url);
        Ok(self.get_state())
    }

    pub async fn unsubscribe_all(&self) {
        let existing: Vec<(ContractSubKey, Value)> = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.scanner_subs.clear();
            g.connected = false;
            std::mem::take(&mut g.contract_subs).into_iter().collect()
        };
        self.relay_stop.store(true, Ordering::SeqCst);
        for (k, c) in existing {
            self.unsubscribe_one(&k, &c).await;
        }
    }

    async fn unsubscribe_one(&self, key: &ContractSubKey, contract: &Value) {
        match key.kind.as_str() {
            "tick" => {
                let _ = self
                    .shioaji
                    .stream_unsubscribe_quote(contract, "Tick", false)
                    .await;
            }
            "odd_tick" => {
                let _ = self
                    .shioaji
                    .stream_unsubscribe_quote(contract, "Tick", true)
                    .await;
            }
            "bidask" => {
                let _ = self
                    .shioaji
                    .stream_unsubscribe_quote(contract, "BidAsk", false)
                    .await;
            }
            _ => {}
        }
    }

    fn ensure_relay_running(&self, base_url: String) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.relay_running {
                return;
            }
            g.relay_running = true;
        }
        self.relay_stop.store(false, Ordering::SeqCst);

        let hub = self.clone();
        tokio::spawn(async move {
            let url = format!("{base_url}/api/v1/stream/data");
            let client = hub.shioaji.http_client().clone();
            if let Ok(resp) = client
                .get(&url)
                .header("Accept", "text/event-stream")
                .timeout(std::time::Duration::from_secs(3600))
                .send()
                .await
            {
                if resp.status().is_success() {
                    let mut stream = resp.bytes_stream();
                    let mut buffer = String::new();
                    let mut ev_name = String::new();
                    let mut data_lines: Vec<String> = Vec::new();

                    while !hub.relay_stop.load(Ordering::SeqCst) {
                        let Some(chunk_res) = stream.next().await else {
                            break;
                        };
                        let Ok(chunk) = chunk_res else {
                            break;
                        };
                        buffer.push_str(&String::from_utf8_lossy(&chunk));
                        while let Some(pos) = buffer.find('\n') {
                            let line = buffer[..pos].trim_end_matches('\r').to_string();
                            buffer.drain(..=pos);
                            if line.is_empty() {
                                if !data_lines.is_empty() || !ev_name.is_empty() {
                                    let event_type = if ev_name.is_empty() {
                                        "tick".to_string()
                                    } else {
                                        std::mem::take(&mut ev_name)
                                    };
                                    let raw = data_lines.join("\n");
                                    data_lines.clear();
                                    let parsed: Value = serde_json::from_str(&raw)
                                        .unwrap_or_else(|_| json!({ "raw": raw }));
                                    if event_type == "scanner_signal" || event_type == "scanner" {
                                        hub.log_scanner_signal(&parsed);
                                    }
                                    let _ = hub.tx.send(StreamEvent {
                                        event: event_type,
                                        data: parsed,
                                    });
                                }
                            } else if let Some(rest) = line.strip_prefix("event:") {
                                ev_name = rest.trim().to_string();
                            } else if let Some(rest) = line.strip_prefix("data:") {
                                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
                            }
                        }
                    }
                }
            }
            let mut g = hub.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.relay_running = false;
            g.connected = false;
        });
    }

    fn log_scanner_signal(&self, payload: &Value) {
        let row = StreamSignalRow {
            received_at: taipei_iso_now(),
            scanner_id: payload
                .get("scanner_id")
                .or_else(|| payload.get("scanner"))
                .and_then(Value::as_str)
                .unwrap_or("signal")
                .to_string(),
            exchange: payload
                .get("exchange")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            code: payload
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            close: payload.get("close").and_then(Value::as_f64),
            pct_chg: payload.get("pct_chg").and_then(Value::as_f64),
            volume: payload.get("volume").and_then(Value::as_i64),
            extra_json: payload.to_string(),
        };
        let _ = self.storage.append_stream_signal(&row, 1000);
    }
}

fn build_desired_sets(req: &StreamSubscriptionReq) -> (BTreeSet<ContractSubKey>, BTreeSet<ScannerSubKey>) {
    let mut contracts = BTreeSet::new();
    for t in &req.ticks {
        if !t.code.trim().is_empty() {
            contracts.insert(ContractSubKey {
                kind: "tick".into(),
                region: t.region.trim().to_uppercase(),
                security_type: t.security_type.trim().to_uppercase(),
                code: t.code.trim().to_uppercase(),
            });
        }
    }
    for t in &req.bidasks {
        if !t.code.trim().is_empty() {
            contracts.insert(ContractSubKey {
                kind: "bidask".into(),
                region: t.region.trim().to_uppercase(),
                security_type: t.security_type.trim().to_uppercase(),
                code: t.code.trim().to_uppercase(),
            });
        }
    }
    for t in &req.odd_lots {
        if !t.code.trim().is_empty() {
            contracts.insert(ContractSubKey {
                kind: "odd_tick".into(),
                region: "TW".into(),
                security_type: "STK".into(),
                code: t.code.trim().to_uppercase(),
            });
        }
    }
    for t in &req.kbars {
        if !t.code.trim().is_empty() {
            contracts.insert(ContractSubKey {
                kind: "kbar".into(),
                region: t.region.trim().to_uppercase(),
                security_type: t.security_type.trim().to_uppercase(),
                code: t.code.trim().to_uppercase(),
            });
        }
    }
    if req.index_streams {
        let indices: Vec<String> = if req.index_codes.is_empty() {
            vec!["IX0001".to_string()]
        } else {
            req.index_codes.clone()
        };
        for idx in indices {
            let norm = idx.trim().to_uppercase();
            if !norm.is_empty() {
                for kind in ["calc_index", "index_contrib", "industry_contrib"] {
                    contracts.insert(ContractSubKey {
                        kind: kind.into(),
                        region: "TW".into(),
                        security_type: "IND".into(),
                        code: norm.clone(),
                    });
                }
            }
        }
    }

    let exchanges: Vec<String> = if req.scanner_exchanges.is_empty() {
        vec!["TSE".to_string()]
    } else {
        req.scanner_exchanges.clone()
    };
    let mut scanners = BTreeSet::new();
    for sc in &req.scanner_signals {
        let name = sc.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        for ex in &exchanges {
            scanners.insert(ScannerSubKey {
                scanner_name: name.clone(),
                exchange: ex.trim().to_uppercase(),
            });
        }
    }
    (contracts, scanners)
}

fn scanner_name_to_wire(name: &str) -> Option<Value> {
    match name {
        "simtrade" => Some(json!("simtrade")),
        "suspend" => Some(json!("suspend")),
        "bid_near_limit_up"
        | "bid_touch_limit_up"
        | "limit_up_unlocked"
        | "ask_near_limit_down"
        | "ask_touch_limit_down"
        | "limit_down_unlocked"
        | "volume_burst" => Some(json!({ "kind": "preset_rule", "id": name })),
        "trade_surge" => Some(json!({ "kind": "preset_rule", "id": "trade_price_surge" })),
        "trade_drop" => Some(json!({ "kind": "preset_rule", "id": "trade_price_drop" })),
        "bid_surge" => Some(json!({ "kind": "preset_rule", "id": "bid_price_surge" })),
        "ask_drop" => Some(json!({ "kind": "preset_rule", "id": "ask_price_drop" })),
        _ => None,
    }
}
