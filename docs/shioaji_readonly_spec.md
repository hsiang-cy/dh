# Shioaji 1.8.1 唯讀規格與全平台功能藍圖（Dahow）

> **適用環境**：Windows / PowerShell 5.1 / Python 3.14 (`uv`) / `shioaji==1.8.1` / SQLite (`data/dahow.db`) / DuckDB 2.0+ (`READ_ONLY` SQLite attach)  
> **實測範圍**：永豐金證券唯讀 API Key（單一證券現貨帳號 `AccountType.Stock`，`signed=True`，無期權/複委託帳號，無下單權限）  
> **最高安全原則**：**全程唯讀（Read-Only Only）**。所有實作與測試嚴格禁止下單、改單、刪單、憑證啟用、圈存／預收寫入、自選股寫入與委託回報訂閱。  
> **分析指標規範**：依使用者明確要求，**全面排除「勝率（Win Rate）」指標**（包含所有 SQL View、Preset、KPI 與 UI 畫面）。

---

## 1. 安全守則（嚴格唯讀紅線）

1. **禁止呼叫任何寫入／下單／憑證方法**：
   - 絕對不可呼叫：`place_order`、`update_order`、`cancel_order`、`place_comboorder`、`cancel_comboorder`、`activate_ca`、`reserve_stock`、`reserve_earmarking`、`create_watchlist`、`delete_watchlist`、`sync_watchlist`、`watchlist_add_contract`、`watchlist_delete_contract`。
2. **登入強制設定**：
   - `api.login(api_key=..., secret_key=..., subscribe_trade=False)` — **永遠設為 `subscribe_trade=False`**。
   - **永遠在 `finally:` 區塊呼叫 `api.logout()`**，避免殘留連線佔用 5 連線上限。
3. **金鑰與個資保護**：
   - 金鑰僅存放於 `.env`，透過 `uv run --env-file .env ...` 載入（不引入額外 dotenv 套件）。
   - 嚴禁於日誌、SQLite、匯出檔或錯誤訊息中輸出 `SJ_API_KEY`、`SJ_SEC_KEY`、`person_id`、`broker_id`、`account_id`、`username` 或 Solace P2P session 識別字串。

---

## 2. Shioaji 1.8.1 架構、版本演進與 AI 輔助開發

### 2.1 三種官方介面（Rust 核心驅動）
Shioaji 1.5+ 底層改由 **Rust 核心（`shioaji._core`）**實作，提供微秒級行情解碼與三種存取方式：
1. **Python 原生套件**（`import shioaji as sj`）：同步 `sj.Shioaji` 與原生非同步 `sj.ShioajiAsync`。
2. **內建 CLI 工具**（已隨 `shioaji==1.8.1` 安裝於 `flet/.venv/Scripts/shioaji.exe`）：支援 `shioaji server`、`auth`、`contracts`、`data`、`portfolio`、`apps` 等指令，預設 TOON 格式輸出。
3. **本機 HTTP + SSE 伺服器**（`shioaji server start`，預設 `http://127.0.0.1:8080`）：
   - OpenAPI 文件：`http://127.0.0.1:8080/docs`
   - REST API：`/api/v1/auth/*`、`/api/v1/data/*`、`/api/v1/portfolio/*`
   - SSE 即時串流：個別端點 `/api/v1/stream/data/*` 或**聚合單一串流端點 `GET /api/v1/stream/data`**（單條 SSE 連線接收所有事件，共用 heartbeat）。
   - 內建安全護欄環境變數：`SJ_AGENT_HARNESS`（`off` / `production` / `all`）可於伺服器層強制控管寫入能力；`SJ_HTTP_AUTH` / `SJ_HTTP_ALLOWED_ORIGINS` 防護跨站請求。
   - 自訂前端部署（Custom Apps）：`shioaji apps upload` 可將靜態前端掛載於 `/apps/<name>/`。

### 2.2 版本演進重點（v1.5 → v1.7 → v1.8.1）

| 版本 | 核心變更 | 對 Dahow 的影響 |
|---|---|---|
| **v1.7.0** | 全新 **Contracts V2（`api.contracts` 小寫）**，按需懶載入、自動保鮮、不需在 `login()` 下載整份合約；拆分為輕量 `BaseContract` 與完整 `*Info`（`StockInfo` / `IndexInfo` / `FuturesInfo` / `OptionInfo` / `WarrantInfo`）。 | 移除舊 `fetch_contract` 登入參數與 `api.fetch_contracts()` 輪詢；大幅節省登入時間與流量。 |
| **v1.7.0** | 指數改用交易所標準代碼（加權 `IX0001`、櫃買 `IX0043`）；`SecurityType.Future` 更名為複數（注意：Python stub 中 `SecurityType.Future` 仍為屬性名，文件標示 `Futures` 需以實測 `sj.SecurityType` 為準）；新增指數即時行情 `QuoteIdxV1`。 | 統一採用 `IX0001`、`IX0043` 作為大盤與櫃買基準。 |
| **v1.7.x** | 新增即時加值資料（`CalculatedIndex`、`IndexContribution`、`IndustryContribution`、`IndexComponents`）、全市場即時訊號掃描（`subscribe_scanner`）、即時 1 分 K 棒推播（`QuoteType.KBar`）、`index_components()` 快照、`time_in_force` 欄位、localhost HTTP 跨站防護與每日輪轉日誌。 | 可直接提供「大盤結構熱圖」與「全市場零流量異動訊號」兩大高價值功能。 |
| **v1.8.0** | **新增美股支援**（`region="US"`：`UsStockInfo`、`UsSnapshot`、`UsTick`/`UsBidAsk`/`UsHalt`、`UsTicks`、`KBars` 含 `Session` 欄、支援盤前/正規/盤後/夜盤 `Overnight`）；**`list_position_detail()` 新增 `unit` 參數支援台股零股明細**；新增 `IntlAccount` 帳務與 `list_dividends()`。 | 本帳號雖無美股複委託帳戶，但**實測可免費查詢並訂閱美股合約、快照、K 棒與即時行情**；台股零股持倉明細應明確傳入 `unit=sj.Unit.Share`。 |
| **v1.8.1** | **新增美國 NASDAQ 指數**（`security_type="IND"`, `region="US"`，如 `NDX`、`COMP` 之合約／快照／K 棒）；模擬帳號支援查詢 `account_balance`、`margin`、`trading_limits`、`settlements`、`list_profit_loss_summary`；移除美股報價 SDK 端計算的 `freshness`/`stale` 欄位；修正 HTTP server 斷線健康檢查。 | 可同步追蹤美股科技指數（`NDX`）與台股加權（`IX0001`）跨市場對照。 |

### 2.3 AI 輔助開發與官方 FAQ 精要
- **官方機器可讀文件**：
  - 索引：`https://sinotrade.github.io/llms.txt`（每篇文件皆有對應 `.../index.md` 純 Markdown 檔）
  - 完整純文字：`https://sinotrade.github.io/llms-full.txt`
- **AI Coding Agent Skills**：官方於 `Sinotrade/Shioaji` 提供 Agent Skill（可透過 `npx skills add Sinotrade/Shioaji`、Claude Code / Codex / Cursor Marketplace 安裝）。
- **常用環境變數與 FAQ**：
  - `SJ_LOG_PATH`：指定 `shioaji.log` 路徑（必須在 `import shioaji` 前設定）。
  - `SJ_CONTRACTS_PATH` / `SJ_HOME_PATH`：指定合約與 token cache 可寫目錄（避免 `ShioajiPermissionError`）。
  - `SJ_TIMEOUT`：Solace 請求逾時毫秒數（預設 `60000`）。
  - `Sign data is timeout`：代表本機時間偏移過大或登入耗時超過 `receive_window`（預設 `30000` ms），需校時或調高 `receive_window`。
  - `Account not acceptable`：帳號未完成條款簽署或 API 模擬測試（`signed=False`），或呼叫不指定 `account` 的介面掃到未簽署子帳號。
  - **串流腳本立即結束**：純 Python 訂閱腳本須以 `threading.Event().wait()` 或 `asyncio` 事件迴圈保活，否則主執行緒結束即斷線。

---

## 3. 官方限制、合理使用規範與關鍵踩坑點（Gotchas）

### 3.1 流量與次數限制表

| 限制項目 | 官方規定 | Dahow 建議保護閾值 |
|---|---|---|
| **每日查詢流量（本帳號）** | 現貨近 30 日 API 整股成交金額為 `0`（**零股不計入**）→ **每日 500 MB**（1~1 億：2 GB；>1 億：10 GB）。**每個開盤日 08:00 重置**。 | 介面頂部常駐 `api.usage()` 流量條；達 80%（400 MB）顯示警示並阻擋非必要大型歷史回補。 |
| **即時行情推播流量** | **`api.subscribe()` / `subscribe_scanner()` / SSE 推播完全不計入流量（0 bytes）**。 | 盤中即時報價**一律使用訂閱推播**，嚴禁輪詢 `snapshots` / `ticks` / `kbars`。 |
| **行情查詢頻率** | `credit_enquires`、`short_stock_sources`、`snapshots`、`ticks`、`kbars` 合計 **10 秒上限 50 次**；**盤中 `ticks` ≤ 10 次/日**、**盤中 `kbars` ≤ 270 次/日**。 | 節流 ≥ 0.25s/次；所有查詢結果快取至 SQLite，盤中禁止自動輪詢歷史資料。 |
| **市場快照批次上限** | `api.snapshots(contracts)` 單次最多 **500 檔**。 | 自動分批（每批 ≤ 200 檔）並僅在使用者點擊或進場初始化時執行。 |
| **帳務查詢頻率** | `list_profit_loss_detail`、`account_balance`、`list_settlements`、`list_profit_loss`、`list_positions`、`margin` 合計 **5 秒上限 25 次**。 | 維持 ≥ **0.25 秒**間隔（4 req/s），並透過 `sync_ranges` 與 `details_fetched` 增量快取跳過已抓區間。 |
| **訂閱數上限** | 單一連線 `api.subscribe()` 上限 **200 個主題**。 | 追蹤活躍訂閱集合，接近上限時提醒並自動釋放隱藏頁籤訂閱。 |
| **同時連線與登入次數** | 同一 `person_id` 最多 **5 條連線**；`api.login()` 每日上限 **1,000 次**。 | 全域單例連線（或統一本機後端維護單一連線），避免短時間重複登入登出。 |
| **違規處置** | 流量超限→行情查詢回傳空值；次數超限→暫停 1 分鐘；連續多次或盤中濫用輪詢→**暫停 IP 與 ID 使用權**（暫停期間反覆重試 `login()` 會延長處罰）。 | 遇 `MarketDataQueryUsageLimitError` 立即停止並回報使用者；禁止無退避重試迴圈。 |

### 3.2 實戰必避踩坑點（Critical Gotchas）

1. **`pr_ratio` 單位不一致（重大陷阱）**：
   - `StockProfitLoss.pr_ratio` 為**小數比例**（如 `0.0555` = 5.55%），同物件的 `StockProfitLoss.pnl_pct` 才是**百分比**（`5.55`）。
   - 反之，`StockProfitLossSummary.pr_ratio` 與 `ProfitLossTotal.pr_ratio` 直接就是**百分比**（`5.55`，與 `pnl_pct` 相同）。
   - 建議：統一以百分比存儲或明確命名 `return_pct` 並於同步層正規化，切勿混用！
2. **`StockPositionDetail` 欄位名稱與實際語意不同**：
   - `d.price` 實際上是**該筆買入總成本（TWD）**，而非買入單價！
   - `d.last_price` 實際上是**該筆目前總市值（TWD）**，而非現價！
   - 單價須由 `d.price / d.quantity`（以股為單位時）推算，且務必傳入 `unit=sj.Unit.Share`（v1.8.0 新增）才能正確反映零股／定期定額股數。
3. **`api.scanners(..., ascending=True)` 排序方向反直覺**：
   - 官方文件明確註記：`ascending=True` 代表**由大到小（降冪）**，`ascending=False` 代表由小到大（升冪）。UI 封裝層應提供明確語意參數 `descending: bool = True` 並映射為 `ascending=descending`。
4. **`api.trading_limits()` 有交易時段限制**：
   - 僅於**交易日 08:30–15:00** 可查；盤後呼叫會回傳 `ServerError (500): no AS400Query Connection`（非權限錯誤）。前端須優雅降級顯示「僅盤中 08:30–15:00 提供，顯示上次快取值」。
5. **`api.list_profit_loss()` 單次查詢上限 12 個月**：
   - 查詢超過 1 年須以 ≤ 360 天自動切段（現有 `storage.py` 已實作 `MAX_CHUNK_DAYS = 360`）。
6. **`api.account_balance()` 銀行支援限制**：
   - 僅支援永豐銀行、分戶帳、LINE Bank；非合作交割銀行可能回傳錯誤訊息於 `errmsg`。
7. **台股 vs 美股時間戳記與分頁差異**：
   - **台股** `Ticks.ts` / `KBars.ts` 為**台北時間（naive）epoch 奈秒**。
   - **美股** `UsTicks.ts` / `KBars.ts` / `UsSnapshot.ts` 為**UTC epoch 奈秒**；美股交易日自 2026-12-06 起於美東 `20:00 ET` 換日（夜盤 `Overnight` 屬於次一交易日）；`UsTicks` 單次最多回傳 **100,000 筆**（無截斷旗標，若 `len(ts) == 100000` 須用 `offset += 100000` 分頁）；美股 `kbars()` 含 `Session` 欄，**尚未提供日 K（1D）**。
8. **`ShioajiAsync` 不可混用 Callback 與 Receiver**：
   - 同一種行情型別只可擇一使用 `set_on_*_callback` 或 `get_*_receiver()`，否則訊息會被分流導致兩邊皆漏資料。
9. **商品合約每日自動更新時段**：
   - `07:50` 期貨合約、`08:00` 台股合約、`14:45` 與 `17:15` 期貨夜盤合約。
10. **已棄用寫法（避免在新程式使用）**：
    - 棄用 `api.quote.*`（改用 `api.subscribe` / `api.unsubscribe`）、`api.Contracts`（改用 `api.contracts`）、`shioaji.constant.*` / `shioaji.data.*`（直接從頂層 `sj.*` 匯入）、`obj.__dict__`（會觸發 `DeprecationWarning`，改用 `obj.dict()`）、舊別名 `Status`/`Kbars`/`UsageStatus`/`SettlementLegacy`。

---

## 4. 本唯讀證券帳號實測相容性矩陣（2026-12-21 實測）

以下皆以 `shioaji==1.8.1`、`simulation=False`、`subscribe_trade=False`、間隔 ≥ 0.35s 安全實測（總耗流量僅 **1.41 MB / 500 MB**，並已正常 `logout()`）：

### 4.1 完全可用之唯讀能力

| 類別 | API 方法 | 實測結果 | 實測耗時 | 備註 |
|---|---|---|---|---|
| **認證／配額** | `login(subscribe_trade=False)`、`list_accounts()`、`usage()`、`logout()` | **可用** | ~377 ms | 1 筆 `AccountType.Stock` (`signed=True`)；500 MB 每日配額 |
| **合約查詢 V2** | `contracts.get()` / `info()` / `list()` (TW STK 3,202 檔、TW IND 227 檔) | **可用** | 0–93 ms | 懶載入，回傳 `BaseContract` / `StockInfo` / `IndexInfo` |
| **美股合約 V2** | `contracts.get("AAPL", region="US")` / `info()`、`get("NDX", region="US", security_type="IND")` | **可用** | 53–447 ms | 含 FactSet RBICS 產業分類、ETF 費用率／配息頻率、NASDAQ 指數 |
| **衍生品合約清單** | `contracts.futures_roots()` (373)、`option_roots()` (41)、`warrant_underlyings()` (882) | **可用** | 12–121 ms | 僅查詢合約規格（含權證履約價／行使比例），不需期權帳號 |
| **證券帳務** | `account_balance()`、`list_positions(unit=Share)`、`list_position_detail(unit=Share)` | **可用** | 52–270 ms | 精確股數、逐筆買入成本／市值／手續費／除息／融資息 |
| **交割與損益** | `settlements()`、`list_settlements()`、`list_profit_loss(unit=Share)`、`list_profit_loss_detail(unit=Share)`、`list_profit_loss_summary()` | **可用** | 21–53 ms | `settlements()` 回傳 T/T+1/T+2 `SettlementV1`；損益支援 12 個月分段回補 |
| **市場快照** | `snapshots([2330])`、`snapshots([IX0001])`、`snapshots([AAPL US])`、`snapshots([NDX US])` | **可用** | 19–32 ms | **台股、台股指數、美股、美股指數皆可查詢！** |
| **全市場日行情** | `daily_quotes(date=..., exclude=True)` | **可用** | 347 ms | **單次呼叫取得全市場 2,003 檔 OHLCV + 筆數 + 成交額！** |
| **歷史 K 棒／Ticks** | `kbars()` (TW & US)、`ticks(AllDay/RangeTime/LastCount)` (TW & US) | **可用** | 15–173 ms | 美股 `kbars` 含 `Session` 欄（盤前/正規/盤後/夜盤） |
| **大盤成分與產業結構** | `index_components(IX0001)`（亦支援 `IX0043`） | **可用** | 175 ms | **單次回傳 1,091 檔成分股權重/點數貢獻 + 32 產業類股漲跌家數與表現！** |
| **排行與籌碼** | `scanners()` (6 種排行)、`credit_enquires()`、`short_stock_sources()` | **可用** | 12–28 ms | 資券餘額、融資成數、融券保證金成數、或有券源 |
| **監理風險名單** | `punish()` (20 檔處置股)、`notice()` (47 檔注意股) | **可用** | 18–30 ms | 撮合間隔、預收上限、處置起迄日、注意原因 |
| **即時行情訂閱（0 流量）** | `subscribe()`：TW `Tick`/`BidAsk`/`Quote`（含 `intraday_odd=True`）、`KBar`、`CalculatedIndex`、`IndexContribution`、`IndustryContribution`、`IndexComponents`；US `Tick`/`TickFull`/`BidAsk`；`subscribe_scanner()` | **可用** | 0–4 ms | 全部 Solace 主題皆回傳 `Response Code: 200 (Subscribe ok)`，不耗查詢流量 |

### 4.2 時段限制、權限受限與帳號不支援項目

| API 方法 | 實測狀態 | 錯誤型別／原因 | Dahow 處理策略 |
|---|---|---|---|
| `trading_limits()` | **時段受限** | 非 08:30–15:00 回傳 `ServerError (500): no AS400Query Connection`（**非 403**） | 僅於交易日 08:30–15:00 同步並快取最新值，盤後顯示快取與時段提示 |
| `stock_reserve_summary()`、`stock_reserve_detail()`、`earmarking_detail()` | **403 無權限** | `ShioajiPermissionError: 403 Token doesn't have permission` | 唯讀金鑰無預收券款權限，UI 隱藏或標示「需交易權限金鑰」 |
| `update_status()`、`order_deal_records()` | **403 無權限** | `ShioajiPermissionError: 403 Token doesn't have permission` | 唯讀金鑰無法查當日委託回報；`list_trades()` 恆為空陣列 |
| `fetch_watchlists()` | **403 無權限** | `ShioajiPermissionError: 403 Token doesn't have permission` | **改以本地 SQLite `watchlists` / `watchlist_items` 資料表管理自選股**（更靈活且支援台美股混編） |
| `margin()` | **無期貨帳號** | `AccountNotProvideError: no futures account found` | 啟動時偵測 `api.futopt_account is not None` 才顯示期貨保證金模組 |
| `list_dividends()` 及 `Intl*` 帳務 | **無複委託帳號** | `ShioajiValueError: UnsupportedAccountOperation` | 僅在帳號列表包含 `AccountType.Intl` 時啟用複委託帳務頁籤（美股行情仍全面可用） |

---

## 5. Shioaji 1.8.1 唯讀 API 完整規格參考（型別與欄位）

### 5.1 認證、流量與連線事件
```python
api = sj.Shioaji(simulation=False)
accounts: list[sj.Account] = api.login(
    api_key: str,
    secret_key: str,
    subscribe_trade: bool = False,   # 唯讀必設 False
    receive_window: int = 30000,
    force_refresh: bool = False,
)
usage: sj.UsageOut = api.usage(timeout: int | None = 30000)
# UsageOut: connections: int, bytes: int, limit_bytes: int, remaining_bytes: int

api.set_event_callback(cb: Callable[[int, int, str, str], None])  # (resp_code, event_code, info, event)
api.set_session_down_callback(cb: Callable[[], None])
api.logout()
```
- 重要 Solace `event_code`：`0` Session Up、`1` Session Down、`12` Reconnecting、`13` Reconnected、`16` Subscribe/Unsubscribe OK、`18` ModifyProp OK。

### 5.2 商品合約 Contracts V2（`api.contracts`）
```python
# 輕量識別物件 BaseContract(security_type, region, exchange, code, target_code)
c = api.contracts.get(code: str, region: Region | str | None = None,
                      security_type: SecurityType | str | None = None,
                      exchange: Exchange | str | None = None) -> BaseContract | None
info = api.contracts.info(base: BaseContract) -> StockInfo | UsStockInfo | IndexInfo | FuturesInfo | OptionInfo | WarrantInfo | None
items = api.contracts.list(kind: SecurityType, region: Region | str | None = None) -> list[BaseContract]
# 衍生品反查（純查詢）
api.contracts.futures_roots(region=None)
api.contracts.futures(root, region=None)
api.contracts.futures_by_underlying(underlying)
api.contracts.option_roots(region=None)
api.contracts.options(root, region=None)
api.contracts.warrant_underlyings(region=None)
api.contracts.warrants(underlying)
api.contracts.tick_bands(info_or_rule)
```
- **`StockInfo`（台股完整欄位）**：`code`, `exchange`, `name`, `category`, `currency`, `unit`, `day_trade` (`Yes`/`OnlyBuy`/`No`), `reference`, `limit_up`, `limit_down`, `margin_trading_balance`, `short_selling_balance`, `trading_suspended`, `margin_loan_ratio`, `margin_quota_lots`, `short_margin_ratio`, `short_quota_lots`, `margin_shortable`, `sbl_shortable`, `below_ref_shortable`, `disposition_level`, `attention_flag`, `etf_constituent`, `settlement_type`, `disposition_match_interval_min`, `disposition_max_lots_single_order`, `disposition_max_lots_total_orders`, `disposition_prepay_ratio`, `update_date: date`。
- **`UsStockInfo`（美股／美股 ETF 欄位）**：`code`, `exchange`, `exchange_mic` (`ExchangeMic`), `name`, `short_name`, `underlying_code`, `instrument_type` (`CS`/`ADR`/`ETF`/`REIT`...), `currency`, `round_lot`, `reference`, `reference_date`, `trading_suspended`, `industry_l1` (`IndustryL1` 14 類), `industry_l2` (`IndustryL2` 37 類), `classification_source`, `fund_category` (`FundCategory`), `fund_sponsor`, `expense_ratio`, `benchmark_index`, `dividend_frequency` (`Monthly`/`Quarterly`/`SemiAnnual`/`Annual`/`Irregular`), `update_date`。
- **`IndexInfo`（台／美指數欄位）**：`code`, `exchange`, `region`, `name`, `reference`, `open_time`, `close_time`, `update_date`。

### 5.3 證券帳務查詢（Stock Account）
```python
api.account_balance(account=None, timeout=30000) -> AccountBalance
# AccountBalance: acc_balance: float, date: str, errmsg: str, status: FetchStatus

api.trading_limits(account=None, timeout=30000) -> TradingLimits  # 僅交易日 08:30-15:00
# TradingLimits: trading_limit, trading_used, trading_available,
#                margin_limit, margin_used, margin_available,
#                short_limit, short_used, short_available, status

api.list_positions(account=None, unit=sj.Unit.Share, timeout=30000) -> list[StockPosition]
# StockPosition: id, code, direction, quantity, price(均價), last_price(現價), pnl,
#                yd_quantity, cond(StockOrderCond), margin_purchase_amount, collateral,
#                short_sale_margin, interest

api.list_position_detail(account=None, detail_id=pos.id, unit=sj.Unit.Share, timeout=30000) -> list[StockPositionDetail]
# StockPositionDetail: date(買入日), code, quantity, price(該筆成本!), last_price(該筆市值!),
#                      dseq, direction, pnl, currency, fee, cond, ex_dividends, interest,
#                      margintrading_amt, collateral

api.settlements(account=None, timeout=30000) -> list[SettlementV1]
# SettlementV1: date: datetime.date, amount: float, T: int (0, 1, 2)

api.list_profit_loss(account=None, begin_date="", end_date="", unit=sj.Unit.Share, timeout=30000) -> list[StockProfitLoss]
# StockProfitLoss: id, code, quantity, pnl, date, dseq, price(賣出價),
#                  pr_ratio(小數如0.0555), pnl_pct(百分比如5.55), cond, seqno

api.list_profit_loss_detail(account=None, detail_id=pl.id, unit=sj.Unit.Share, timeout=30000) -> list[StockProfitDetail]
# StockProfitDetail: date(買入日), code, quantity, dseq, fee, tax, currency, price(買入價),
#                    cost, rep_margintrading_amt, rep_collateral, rep_margin, shortselling_fee,
#                    ex_dividend_amt, interest, trade_type(Common/DayTrade), cond

api.list_profit_loss_summary(account=None, begin_date="", end_date="", timeout=30000) -> ProfitLossSummaryTotal
# ProfitLossSummaryTotal: profitloss_summary: list[StockProfitLossSummary], total: ProfitLossTotal, status
# StockProfitLossSummary: code, quantity, entry_price, cover_price, pnl, currency,
#                         entry_cost, cover_cost, buy_cost, sell_cost, pr_ratio(%), pnl_pct(%), cond
# ProfitLossTotal: entry_amount, cover_amount, quantity, buy_cost, sell_cost, pnl, pr_ratio(%), pnl_pct(%)
```

### 5.4 市場數據與歷史行情查詢
```python
api.snapshots(contracts: list[ContractIdentifier], timeout=30000) -> list[Snapshot | UsSnapshot]
# Snapshot(TW): ts, code, exchange, open, high, low, close, tick_type, change_price, change_rate,
#               change_type, average_price, volume, total_volume, amount, total_amount,
#               yesterday_volume, buy_price, buy_volume, sell_price, sell_volume, volume_ratio
# UsSnapshot(US): 上述欄位 + reference, tradable_status, last_price, ext_close, ext_high, ext_low,
#                 datetime(UTC), trade_date(ET), session(UsTradingSession), security_type

api.daily_quotes(date: datetime.date | None = None, exclude: bool = True, timeout=30000) -> DailyQuotes
# DailyQuotes(columnar): Date, Code, Open, High, Low, Close, Volume, Transaction, Amount

api.kbars(contract, start=None, end=None, timeout=30000, *, sessions: list[UsTradingSession] | None = None) -> KBars
# KBars(columnar): ts(ns), Open, High, Low, Close, Volume, Amount, Session(US only: 1前/2正/3後/4夜)

api.ticks(contract, date=None, query_type=TicksQueryType.AllDay, time_start=None, time_end=None,
          last_cnt=None, timeout=30000, *, full: bool = False, sessions=None, offset: int = 0) -> Ticks | UsTicks
# Ticks(TW): ts, close, volume, bid_price, bid_volume, ask_price, ask_volume, tick_type
# UsTicks(US): 上述欄位 + session, updates_last, odd_lot, datetime(UTC)（單頁上限 100,000 筆）

api.scanners(scanner_type: ScannerType, date=None, ascending=True, count=100, timeout=30000) -> list[ScannerItem]
# ScannerType: ChangePercentRank, ChangePriceRank, DayRangeRank, VolumeRank, AmountRank, TickCountRank
# ScannerItem: date, code, name, ts, open, high, low, close, price_range, tick_type, change_price,
#              change_type, average_price, volume, total_volume, amount, total_amount,
#              yesterday_volume, volume_ratio, buy_price, buy_volume, sell_price, sell_volume,
#              bid_orders, bid_volumes, ask_orders, ask_volumes, rank_value

api.credit_enquires(contracts: list[ContractIdentifier], timeout=30000) -> list[CreditEnquire]
# CreditEnquire: update_time, system, stock_id, margin_unit, short_unit, margin_loan_ratio, short_margin_ratio

api.short_stock_sources(contracts: list[ContractIdentifier], timeout=30000) -> list[ShortStockSource]
# ShortStockSource: code, short_stock_source, ts

api.punish(timeout=30000) -> Punish
# Punish(columnar): code, start_date, end_date, updated_at, interval, unit_limit, total_limit, description, announced_date

api.notice(timeout=30000) -> Notice
# Notice(columnar): code, updated_at, close, reason, announced_date

api.index_components(index: ContractIdentifier, timeout=30000) -> IndexComponents
# IndexComponents: refresh_state, contract, currency, date, time, calculated_at, reference_date,
#                  market_phase, simtrade, classification, weight_method, total_amount,
#                  entries: list[IndexComponentEntry], groups: list[IndexComponentGroup]
# IndexComponentEntry: contract, category, price, reference, price_chg, pct_chg, points,
#                      reference_weight_ppm, total_amount, amount_share_bps, price_source,
#                      trading_status, data_status, source_at
# IndexComponentGroup: category, name, item_count, equal_weight_pct_chg, weighted_pct_chg,
#                      points, reference_weight_ppm, total_amount, amount_share_bps,
#                      advance_count, decline_count, unchanged_count, breadth_bps
```

### 5.5 即時行情、加值資料與市場訊號串流（零流量）

| 串流類型 | 訂閱方式 | Callback / Receiver | 關鍵資料欄位 |
|---|---|---|---|
| **台股成交 / 五檔 / 合併報價** | `subscribe(c, QuoteType.Tick / BidAsk / Quote, intraday_odd=False\|True)` | `on_tick_stk_v1` / `on_bidask_stk_v1` / `on_quote_stk_v1` | `TickSTKv1`（價量、內外盤累計、盤後零股、定盤、試撮/暫停）、`BidAskSTKv1`（五檔價量與增減）、`QuoteSTKv1`（合併+`avail_borrowing`） |
| **台股即時 1 分 K** | `subscribe(c, QuoteType.KBar)` | `on_kbar` / `get_kbar_receiver` | `KBar(code, date, time, open, high, low, close, volume, amount, tick_count)` |
| **指數即時報價** | `subscribe(c_idx, QuoteType.Quote)` | `on_quote_idx_v1` | `QuoteIdxV1`（開高低收、成交額、`limit_up_count`/`raise_count`/`flat_count`/`fall_count`/`limit_down_count`） |
| **自算即時指數** | `subscribe(IX0001\|IX0043, QuoteType.CalculatedIndex)` | `on_calculated_index` | `CalculatedIndex(code, date, time, open, high, low, close, total_amount, price_chg, pct_chg, simtrade)` |
| **指數成分點數貢獻** | `subscribe(IX0001\|IX0043, QuoteType.IndexContribution, ranking=ContributionRanking.*)` | `on_index_contribution` | `Top10` / `Abs10` / `Positive25` / `Negative25` 成分股點數貢獻 |
| **產業點數貢獻** | `subscribe(IX0001\|IX0043, QuoteType.IndustryContribution)` | `on_industry_contribution` | `IndustryContribution(entries=[category, points], index_close, index_price_chg)` |
| **成分股／產業投影排行** | `subscribe(IX0001\|IX0043, QuoteType.IndexComponents, projection=IndexComponentsProjection.*)` | `on_index_components` | 支援 `component_ranking`、`group_metric`、`group_ranking`（注意：僅允許官方合法 metric/order/limit 組合，退訂須傳相同 `projection`） |
| **全市場即時訊號** | `subscribe_scanner(scanner, region=Region.TW, security_type=SecurityType.Stock, exchange=TSE\|OTC)` | `on_scanner` / `get_scanner_receiver` | `LimitScanner`（6 規則：近/觸/開漲跌停）、`PriceMoveScanner`（`trade_surge`/`trade_drop`/`bid_surge`/`ask_drop`：1秒內>1%且≥3 tick）、`VolumeScanner.burst()`（單筆金額破當日動態門檻）、`StreamScanner.Simtrade`/`Suspend`；斷線重連推送 `ScannerGapEvent` |
| **美股即時報價與暫停** | `subscribe(c_us, QuoteType.Tick / TickFull / BidAsk)`、`subscribe_halt_stk_us()` | `on_tick_stk_us_v1` / `on_bidask_stk_us_v1` / `on_halt_stk_us_v1` | `UsTick`（含 `session`、`odd_lot`、`updates_last`、`ext_close`）、`UsBidAsk`（最佳一檔）、`UsHalt`（配合 `us_tradable(c)` / `us_halts()`） |

---

## 6. SQLite 本地快取 Schema 擴充設計（`data/dahow.db`）

保留現有 9 張表（`meta`, `sync_ranges`, `contracts`, `profit_loss`, `profit_loss_details`, `positions`, `position_details`, `settlements`, `account_snapshots`）完全向下相容，並採 **Additive Migration** 新增以下欄位與資料表：

### 6.1 現有表擴充建議
- **`contracts`**：透過 `ALTER TABLE` 增量擴充（若欄位不存在則補上）：`region TEXT NOT NULL DEFAULT 'TW'`、`security_type TEXT NOT NULL DEFAULT 'STK'`、`limit_up REAL`、`limit_down REAL`、`day_trade TEXT NOT NULL DEFAULT ''`、`margin_loan_ratio REAL`、`short_margin_ratio REAL`、`margin_shortable INTEGER`、`sbl_shortable INTEGER`、`disposition_level INTEGER DEFAULT 0`、`attention_flag INTEGER DEFAULT 0`、`etf_constituent INTEGER DEFAULT 0`、`settlement_type TEXT DEFAULT ''`、`extra_json TEXT DEFAULT '{}'`（存放美股 RBICS `industry_l1`/`l2`、ETF `expense_ratio`/`fund_sponsor`/`dividend_frequency` 等延伸屬性）。
  - *備註*：因美股與台股代碼可能衝突，建議同步新增複合主鍵表 `contract_catalog(region, security_type, code)`，同時維持舊 `contracts(code)` 供現有查詢無縫使用。

### 6.2 新增資料表 DDL

```sql
-- 1. 跨市場商品主檔（支援 TW/US 股票、指數）
CREATE TABLE IF NOT EXISTS contract_catalog (
    region TEXT NOT NULL,           -- 'TW' | 'US'
    security_type TEXT NOT NULL,    -- 'STK' | 'IND' | 'FUT' | 'OPT' | 'WRT'
    code TEXT NOT NULL,
    exchange TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    currency TEXT NOT NULL DEFAULT 'TWD',
    reference REAL,
    limit_up REAL,
    limit_down REAL,
    day_trade TEXT NOT NULL DEFAULT '',
    margin_loan_ratio REAL,
    short_margin_ratio REAL,
    margin_shortable INTEGER NOT NULL DEFAULT 0,
    sbl_shortable INTEGER NOT NULL DEFAULT 0,
    disposition_level INTEGER NOT NULL DEFAULT 0,
    attention_flag INTEGER NOT NULL DEFAULT 0,
    etf_constituent INTEGER NOT NULL DEFAULT 0,
    trading_suspended INTEGER NOT NULL DEFAULT 0,
    industry_l1 TEXT NOT NULL DEFAULT '',
    industry_l2 TEXT NOT NULL DEFAULT '',
    fund_category TEXT NOT NULL DEFAULT '',
    fund_sponsor TEXT NOT NULL DEFAULT '',
    expense_ratio REAL,
    dividend_frequency TEXT NOT NULL DEFAULT '',
    update_date TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (region, security_type, code)
);
CREATE INDEX IF NOT EXISTS idx_cc_code ON contract_catalog(code);

-- 2. 本地自選股清單（因唯讀金鑰 fetch_watchlists 為 403，改由 SQLite 管理）
CREATE TABLE IF NOT EXISTS watchlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS watchlist_items (
    watchlist_id INTEGER NOT NULL REFERENCES watchlists(id) ON DELETE CASCADE,
    region TEXT NOT NULL DEFAULT 'TW',
    security_type TEXT NOT NULL DEFAULT 'STK',
    code TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0,
    added_at TEXT NOT NULL,
    PRIMARY KEY (watchlist_id, region, security_type, code)
);

-- 3. 交易額度快照（僅於交易日 08:30-15:00 更新）
CREATE TABLE IF NOT EXISTS trading_limits_snapshots (
    snapshot_date TEXT PRIMARY KEY,
    trading_limit INTEGER NOT NULL,
    trading_used INTEGER NOT NULL,
    trading_available INTEGER NOT NULL,
    margin_limit INTEGER NOT NULL,
    margin_used INTEGER NOT NULL,
    margin_available INTEGER NOT NULL,
    short_limit INTEGER NOT NULL,
    short_used INTEGER NOT NULL,
    short_available INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);

-- 4. 官方已實現損益彙總快取（供與逐筆計算核對）
CREATE TABLE IF NOT EXISTS profit_loss_summaries (
    begin_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    code TEXT NOT NULL,
    cond TEXT NOT NULL DEFAULT 'Cash',
    quantity INTEGER NOT NULL,
    entry_price REAL NOT NULL,
    cover_price REAL NOT NULL,
    entry_cost REAL NOT NULL,
    cover_cost REAL NOT NULL,
    buy_cost REAL NOT NULL,
    sell_cost REAL NOT NULL,
    pnl REAL NOT NULL,
    pnl_pct REAL NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (begin_date, end_date, code, cond)
);

-- 5. 市場快照快取（支援 TW Snapshot 與 US UsSnapshot）
CREATE TABLE IF NOT EXISTS market_snapshots (
    region TEXT NOT NULL,
    security_type TEXT NOT NULL,
    code TEXT NOT NULL,
    exchange TEXT NOT NULL,
    ts INTEGER NOT NULL,
    trade_date TEXT NOT NULL DEFAULT '',
    session TEXT NOT NULL DEFAULT '',
    open REAL,
    high REAL,
    low REAL,
    close REAL,
    reference REAL,
    change_price REAL,
    change_rate REAL,
    change_type TEXT NOT NULL DEFAULT '',
    average_price REAL,
    volume INTEGER,
    total_volume INTEGER,
    amount REAL,
    total_amount REAL,
    yesterday_volume REAL,
    volume_ratio REAL,
    buy_price REAL,
    buy_volume REAL,
    sell_price REAL,
    sell_volume REAL,
    ext_close REAL,
    ext_high REAL,
    ext_low REAL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (region, security_type, code)
);

-- 6. 全市場每日行情（api.daily_quotes，一次抓全市場 2,000+ 檔）
CREATE TABLE IF NOT EXISTS daily_quotes (
    trade_date TEXT NOT NULL,
    code TEXT NOT NULL,
    open REAL NOT NULL,
    high REAL NOT NULL,
    low REAL NOT NULL,
    close REAL NOT NULL,
    volume INTEGER NOT NULL,
    transactions INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (trade_date, code)
);
CREATE INDEX IF NOT EXISTS idx_dq_code_date ON daily_quotes(code, trade_date);

-- 7. 歷史 1 分 K 棒快取（支援台股與美股，以 DuckDB time_bucket 重採樣）
CREATE TABLE IF NOT EXISTS kbars (
    region TEXT NOT NULL,
    code TEXT NOT NULL,
    ts INTEGER NOT NULL,            -- epoch ns (TW: Taipei naive; US: UTC)
    open REAL NOT NULL,
    high REAL NOT NULL,
    low REAL NOT NULL,
    close REAL NOT NULL,
    volume INTEGER NOT NULL,
    amount REAL NOT NULL,
    session INTEGER NOT NULL DEFAULT 0, -- 0=TW, 1=Pre, 2=Reg, 3=After, 4=Overnight
    PRIMARY KEY (region, code, ts)
);
CREATE INDEX IF NOT EXISTS idx_kbars_lookup ON kbars(region, code, ts);

-- 8. 處置股與注意股（監理風控）
CREATE TABLE IF NOT EXISTS regulatory_punish (
    code TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    announced_date TEXT NOT NULL DEFAULT '',
    interval TEXT NOT NULL DEFAULT '',
    unit_limit REAL,
    total_limit REAL,
    description TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (code, start_date, end_date)
);

CREATE TABLE IF NOT EXISTS regulatory_notice (
    code TEXT NOT NULL,
    announced_date TEXT NOT NULL,
    close REAL,
    reason TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (code, announced_date)
);

-- 9. 資券餘額與或有券源快照
CREATE TABLE IF NOT EXISTS credit_enquires (
    code TEXT PRIMARY KEY,
    update_time TEXT NOT NULL,
    system TEXT NOT NULL DEFAULT '',
    margin_unit INTEGER NOT NULL,
    short_unit INTEGER NOT NULL,
    margin_loan_ratio INTEGER NOT NULL,
    short_margin_ratio INTEGER NOT NULL,
    synced_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS short_stock_sources (
    code TEXT PRIMARY KEY,
    short_stock_source INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    synced_at TEXT NOT NULL
);

-- 10. 盤中／盤後排行榜快照（6 種 ScannerType）
CREATE TABLE IF NOT EXISTS scanner_snapshots (
    scanner_type TEXT NOT NULL,
    trade_date TEXT NOT NULL,
    rank_pos INTEGER NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    ts INTEGER NOT NULL,
    open REAL,
    high REAL,
    low REAL,
    close REAL,
    price_range REAL,
    change_price REAL,
    average_price REAL,
    total_volume INTEGER,
    total_amount INTEGER,
    yesterday_volume INTEGER,
    volume_ratio REAL,
    bid_volumes INTEGER,
    ask_volumes INTEGER,
    rank_value REAL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (scanner_type, trade_date, rank_pos)
);

-- 11. 大盤成分股與產業類股結構（api.index_components）
CREATE TABLE IF NOT EXISTS index_components_snapshot (
    index_code TEXT NOT NULL,       -- 'IX0001' | 'IX0043'
    code TEXT NOT NULL,
    category TEXT NOT NULL,
    price REAL,
    reference REAL,
    price_chg REAL,
    pct_chg REAL,
    points REAL,
    reference_weight_ppm INTEGER,
    total_amount INTEGER,
    amount_share_bps INTEGER,
    trading_status TEXT NOT NULL DEFAULT '',
    calculated_at TEXT NOT NULL,
    PRIMARY KEY (index_code, code)
);

CREATE TABLE IF NOT EXISTS index_industry_groups (
    index_code TEXT NOT NULL,
    category TEXT NOT NULL,
    name TEXT NOT NULL,
    item_count INTEGER NOT NULL,
    equal_weight_pct_chg REAL,
    weighted_pct_chg REAL,
    points REAL,
    reference_weight_ppm INTEGER,
    total_amount INTEGER,
    amount_share_bps INTEGER,
    advance_count INTEGER NOT NULL,
    decline_count INTEGER NOT NULL,
    unchanged_count INTEGER NOT NULL,
    breadth_bps INTEGER NOT NULL,
    calculated_at TEXT NOT NULL,
    PRIMARY KEY (index_code, category)
);

-- 12. 即時市場訊號紀錄（交易時段 subscribe_scanner 落盤，保留近期）
CREATE TABLE IF NOT EXISTS stream_signals_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    received_at TEXT NOT NULL,
    scanner_id TEXT NOT NULL,       -- e.g. 'volume_burst', 'trade_surge', 'bid_touch_limit_up'
    exchange TEXT NOT NULL,
    code TEXT NOT NULL,
    close REAL,
    pct_chg REAL,
    volume INTEGER,
    extra_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_signals_time ON stream_signals_log(received_at DESC);
```

---

## 7. DuckDB 2.0+ 分析 Views 與內建查詢範本（嚴格不含勝率）

> 所有 DuckDB 查詢皆採 `ATTACH '<db>' AS sdb (TYPE sqlite, READ_ONLY)`，確保唯讀隔離。**以下全數排除「勝率（win_rate / 勝率百分比）」。**

### 7.1 核心 TEMP Views

1. **`v_realized_trades`**（延續並強化現有視圖）：
   - 關聯 `profit_loss` + `profit_loss_details` 彙總 + `contracts`，輸出 `date`, `code`, `name`, `quantity`, `sell_price`, `sell_amount`, `pnl`, `return_pct`（統一為百分比：`100.0 * pnl / NULLIF(buy_cost, 0)`）, `buy_cost`, `avg_buy_price`, `total_fee`, `total_tax`, `ex_dividend_amt`, `holding_days`。
2. **`v_positions_enriched`**：
   - 關聯 `positions` + `position_details` 彙總 + `contract_catalog` + `market_snapshots` + `credit_enquires` + `short_stock_sources` + `index_components_snapshot`（大盤權重 ppm）+ 當日有效 `regulatory_punish` / `regulatory_notice` 旗標。
3. **`v_portfolio_risk_radar`**：
   - 合併「目前持股」與「自選股」代碼，交叉比對 `regulatory_punish`（當日處置中）、`regulatory_notice`（近 5 日注意股）、`contract_catalog.trading_suspended` 與 `credit_enquires`（資券剩餘為 0 或高融資成數）。
4. **`v_daily_market_breadth`**：
   - 以 `daily_quotes` 計算每日全市場成交家數、總成交金額、收紅／收黑／平盤家數、平均振幅 `(high - low) / NULLIF(open, 0)`。

### 7.2 內建 10 組 DuckDB 2.0+ SQL Presets（全數不含勝率）

1. **`monthly_pnl` — 月度已實現損益、報酬率與累計走勢**
```sql
SELECT
    strftime(CAST(date AS DATE), '%Y-%m') AS 月份,
    COUNT(*) AS 筆數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(sell_amount), 0) AS 賣出金額,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 月報酬率百分比,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計,
    ROUND(SUM(SUM(pnl)) OVER (ORDER BY strftime(CAST(date AS DATE), '%Y-%m')), 0) AS 累計損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 1 DESC;
```

2. **`by_symbol` — 各標的已實現損益、報酬率與持有天數排行**
```sql
SELECT
    code AS 代碼,
    name AS 名稱,
    COUNT(*) AS 次數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 報酬率百分比,
    ROUND(AVG(holding_days), 1) AS 平均持有天數,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計
FROM v_realized_trades
GROUP BY code, name
ORDER BY 已實現損益 DESC;
```

3. **`holding_buckets` — 持有天數區間損益與報酬分布（無勝率）**
```sql
SELECT
    CASE
        WHEN holding_days IS NULL THEN '未載入明細'
        WHEN holding_days <= 7 THEN '0~7 天（短線）'
        WHEN holding_days <= 30 THEN '8~30 天（月內）'
        WHEN holding_days <= 90 THEN '31~90 天（季內）'
        WHEN holding_days <= 180 THEN '91~180 天（半年）'
        ELSE '180 天以上（長抱）'
    END AS 持有區間,
    COUNT(*) AS 筆數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 總損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 區間報酬率百分比,
    ROUND(AVG(pnl), 0) AS 平均單筆損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 總損益 DESC;
```

4. **`dca_vs_lot` — 目前持股：零股／定期定額 vs 整張成本與含息報酬比較**
```sql
SELECT
    pd.code AS 代碼,
    COALESCE(c.name, pd.code) AS 名稱,
    CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS 買入類型,
    COUNT(*) AS 買入次數,
    SUM(pd.quantity) AS 總股數,
    ROUND(SUM(pd.cost), 0) AS 總成本,
    ROUND(SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0), 2) AS 平均成本,
    ROUND(SUM(pd.pnl), 0) AS 未實現損益,
    ROUND(SUM(pd.ex_dividends), 0) AS 累計除息,
    ROUND(SUM(pd.pnl + pd.ex_dividends), 0) AS 含息損益,
    ROUND(100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0), 2) AS 含息報酬率百分比
FROM position_details pd
LEFT JOIN contracts c ON c.code = pd.code
GROUP BY 1, 2, 3
ORDER BY pd.code, 買入類型;
```

5. **`buy_calendar` — 目前持股：各月投入資金分布**
```sql
SELECT
    strftime(CAST(buy_date AS DATE), '%Y-%m') AS 買入月份,
    COUNT(*) AS 買入筆數,
    COUNT(DISTINCT code) AS 標的數,
    ROUND(SUM(cost), 0) AS 投入金額,
    ROUND(SUM(fee), 0) AS 手續費,
    ROUND(SUM(pnl), 0) AS 該批未實現損益
FROM position_details
GROUP BY 1
ORDER BY 1 DESC;
```

6. **`portfolio_risk_radar` — 持股與自選股監理／籌碼風險雷達**
```sql
WITH tracked AS (
    SELECT code, '持股' AS 來源 FROM positions
    UNION
    SELECT code, '自選' AS 來源 FROM watchlist_items WHERE region = 'TW' AND security_type = 'STK'
)
SELECT
    t.code AS 代碼,
    COALESCE(c.name, t.code) AS 名稱,
    STRING_AGG(DISTINCT t.來源, '+') AS 追蹤來源,
    CASE WHEN p.code IS NOT NULL THEN '處置(' || p.interval || ')' ELSE '' END AS 處置狀態,
    COALESCE(p.end_date, '') AS 處置迄日,
    CASE WHEN n.code IS NOT NULL THEN '注意(' || n.announced_date || ')' ELSE '' END AS 注意狀態,
    ce.margin_unit AS 融資剩餘張,
    ce.short_unit AS 融券剩餘張,
    ss.short_stock_source AS 或有券源
FROM tracked t
LEFT JOIN contracts c ON c.code = t.code
LEFT JOIN regulatory_punish p ON p.code = t.code AND p.end_date >= strftime(current_date, '%Y-%m-%d')
LEFT JOIN (
    SELECT code, MAX(announced_date) AS announced_date FROM regulatory_notice GROUP BY code
) n ON n.code = t.code
LEFT JOIN credit_enquires ce ON ce.code = t.code
LEFT JOIN short_stock_sources ss ON ss.code = t.code
GROUP BY 1, 2, 4, 5, 6, 7, 8, 9
ORDER BY (CASE WHEN p.code IS NOT NULL THEN 0 WHEN n.code IS NOT NULL THEN 1 ELSE 2 END), t.code;
```

7. **`industry_structure` — 加權指數 32 產業點數貢獻與強弱廣度**
```sql
SELECT
    category AS 產業代碼,
    name AS 產業名稱,
    item_count AS 家數,
    ROUND(weighted_pct_chg, 2) AS 加權漲跌幅百分比,
    ROUND(equal_weight_pct_chg, 2) AS 等權漲跌幅百分比,
    ROUND(points, 2) AS 貢獻點數,
    ROUND(reference_weight_ppm / 10000.0, 2) AS 權重百分比,
    ROUND(amount_share_bps / 100.0, 2) AS 成交占比百分比,
    advance_count AS 上漲,
    decline_count AS 下跌,
    ROUND(breadth_bps / 100.0, 1) AS 廣度百分比
FROM index_industry_groups
WHERE index_code = 'IX0001'
ORDER BY points DESC;
```

8. **`kbar_15m_vwap` — 1 分 K 棒即時重採樣（15 分 K + VWAP，DuckDB `time_bucket`）**
```sql
SELECT
    code AS 代碼,
    time_bucket(INTERVAL '15 minutes', epoch_ns(ts)) AS 時間區間,
    arg_min(open, ts) AS 開盤,
    MAX(high) AS 最高,
    MIN(low) AS 最低,
    arg_max(close, ts) AS 收盤,
    SUM(volume) AS 成交量,
    ROUND(SUM(amount) / NULLIF(SUM(volume) * 1000.0, 0), 2) AS 區間均價估算
FROM kbars
WHERE region = 'TW'
GROUP BY 1, 2
ORDER BY 1, 2 DESC
LIMIT 200;
```

9. **`market_top_turnover` — 全市場日行情高成交額與振幅篩選（`daily_quotes`）**
```sql
WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)
SELECT
    dq.trade_date AS 日期,
    dq.code AS 代碼,
    COALESCE(c.name, dq.code) AS 名稱,
    dq.open AS 開盤,
    dq.high AS 最高,
    dq.low AS 最低,
    dq.close AS 收盤,
    ROUND(100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0), 2) AS 日內振幅百分比,
    dq.volume AS 成交量張,
    ROUND(dq.amount / 1e8, 2) AS 成交額億
FROM daily_quotes dq
JOIN latest l ON l.d = dq.trade_date
LEFT JOIN contracts c ON c.code = dq.code
ORDER BY dq.amount DESC
LIMIT 50;
```

10. **`net_worth_history` — 資產淨值與現金／持股配置走勢**
```sql
SELECT
    snapshot_date AS 日期,
    ROUND(COALESCE(acc_balance, 0), 0) AS 銀行餘額,
    ROUND(COALESCE(total_cost, 0), 0) AS 持股成本,
    ROUND(COALESCE(total_market_value, 0), 0) AS 持股市值,
    ROUND(COALESCE(total_unrealized_pnl, 0), 0) AS 未實現損益,
    ROUND(COALESCE(total_ex_dividends, 0), 0) AS 累計除息,
    ROUND(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0) AS 總資產估算,
    ROUND(100.0 * COALESCE(total_market_value, 0) / NULLIF(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0), 1) AS 持股水位百分比
FROM account_snapshots
ORDER BY snapshot_date DESC;
```

---

## 8. 四大前端統一功能與頁籤藍圖（Flet / CEF / Tauri / Dioxus）

所有四個前端（`flet`、`cef`、`tauri`、`Dioxus`）共用同一份 SQLite 快取結構、DuckDB 2.0+ 分析查詢與一致的 8 頁籤功能體驗（**所有畫面皆遵循台股紅漲綠跌語意，且全站無「勝率」指標**）：

### 全域頂部狀態列（Persistent Header）
- **唯讀安全徽章**（Read-Only Mode）
- **帳戶餘額 & 下筆交割款**（T / T+1 / T+2 金額預覽）
- **API 流量配額表**（`已用 MB / 500 MB` 進度條 + 連線數，來自 `api.usage()`）
- **市場時段指示燈**（台股盤中／盤後、美股盤前／正規／盤後／夜盤）
- **增量同步控制抽屜**（日期區間快選：近 3 月／今年以來／近 1 年／近 3 年；勾選同步項目：已實現+明細、持股+明細+交割+餘額、監理處置/注意股、大盤結構；可隨時取消）

### 統一 8 大功能頁籤

| 頁籤 | 名稱 | 核心資料來源 | 主要元件與互動功能 |
|---|---|---|---|
| **1** | **總覽（Overview）** | `account_snapshots`, `v_realized_trades`, `positions`, `settlements`, `trading_limits_snapshots`, `v_portfolio_risk_radar` | 總資產淨值卡、未實現+含息總損益卡、已實現損益與報酬率卡（**無勝率**，改顯示**報酬率、毛利/毛損、平均持有天數、稅費總計**）、月度損益與累計走勢圖、各標的損益排行、T/T+1/T+2 交割日曆、電子／資券交易額度（盤中 08:30–15:00 更新）、持股風險警示橫幅 |
| **2** | **目前持股（Positions）** | `list_positions(unit=Share)`, `list_position_detail(unit=Share)`, `market_snapshots`, `regulatory_*` | 精確股數持倉表（含均價、現價、未實現損益、累計除息、含息報酬率、處置／注意／當沖標籤）、展開檢視逐筆買入明細（日期、股數、成本、市值、手續費、融資息）、定期定額／零股 vs 整張成本比較視圖、CSV 匯出 |
| **3** | **已實現損益（Realized）** | `list_profit_loss(unit=Share)`, `list_profit_loss_detail(unit=Share)`, `list_profit_loss_summary` | 日期／關鍵字／獲利或虧損篩選、多欄位排序（日期／損益／報酬率）、分頁列表、展開買入配對明細（成本、手續費、證交稅、除息、持有天數）、官方 `profit_loss_summary` 總表對帳面板、CSV 匯出 |
| **4** | **自選與即時看盤（Watchlist & Live）** | `watchlists`, `watchlist_items`, `snapshots`, `subscribe(Tick/BidAsk/Quote + intraday_odd / US Tick/BidAsk/Halt)` | 多群組本地自選股（支援**台股、台股指數 `IX0001`/`IX0043`、美股 `AAPL` 等、NASDAQ 指數 `NDX`**）；單鍵更新快照（不輪詢）＋**零流量即時串流開關**；五檔委買委賣報價梯（BidAsk）、盤中零股即時成交、美股盤前/正規/盤後/夜盤與暫停交易（`UsHalt`）狀態燈 |
| **5** | **K 線與個股健檢（Charts & Inspector）** | `kbars`, `ticks`, `contracts.info`, `credit_enquires`, `short_stock_sources`, `subscribe(KBar)` | K 線圖（由 DuckDB `time_bucket` 切換 1m / 5m / 15m / 60m / 1D + 成交量 + VWAP，盤中支援即時 1m KBar 推播）；右側個股規格卡（台股漲跌停、現股當沖、資券成數與餘額、或有券源、ETF 成分股；美股顯示 FactSet RBICS 產業、ETF 費用率與配息頻率）；盤後單日 Ticks 逐筆檢視器（控管盤中 ≤10 次限額） |
| **6** | **大盤結構與市場雷達（Market Radar）** | `index_components`, `scanners`, `daily_quotes`, `subscribe(CalculatedIndex / IndexContribution / IndustryContribution / IndexComponents)`, `subscribe_scanner()` | 三子視圖：① **大盤結構熱圖**：`IX0001`/`IX0043` 32 產業漲跌幅、貢獻點數、成交占比、上漲/下跌廣度＋前 25 權值點數貢獻股（盤中零流量即時推播）；② **即時異動訊號牆**：訂閱漲跌停觸及／打開、價格急拉急殺、單筆爆量、試撮／暫停；③ **排行與全市場篩選**：6 種 `ScannerType` 排行榜＋`daily_quotes` 全市場 2,000+ 檔盤後條件篩選 |
| **7** | **風控監理與籌碼（Risk & Credit）** | `punish()`, `notice()`, `credit_enquires()`, `short_stock_sources()` | 全市場現行處置股列表（起迄日、5/20 分鐘撮合間隔、單筆／單日上限、處置說明）與注意股列表（公告日、收盤價、注意原因），自動高亮標記使用者持股與自選股；批次查詢持股／自選股的資券剩餘與或有券源 |
| **8** | **DuckDB SQL 工作台（SQL Studio）** | DuckDB 2.0+ (`READ_ONLY` SQLite attach) | 內建 10 組無勝率分析範本下拉快選、左側 Schema 與 View 瀏覽器、唯讀 SQL 編輯器（封鎖 DML/DDL）、查詢耗時毫秒顯示、結果表格檢視與 CSV / JSON 匯出 |

---

## 9. 實作優先順序建議（供各子專案對齊）

1. **核心共用層優先**：擴充 SQLite Schema（Section 6）與 DuckDB 2.0+ `AnalyticsEngine`（Section 7，全面移除勝率），將唯讀 Shioaji 同步與即時串流封裝成清晰服務介面（Python 模組供 Flet 直呼，同時可由本機 HTTP+SSE 後端供 CEF / Tauri / Dioxus 呼叫）。
2. **Phase A（帳務與風控深化）**：補齊 `list_profit_loss_summary`、`trading_limits`（08:30–15:00 條件同步）、`punish` / `notice`、`credit_enquires` / `short_stock_sources` 與本地 `watchlists`。
3. **Phase B（市場結構與圖表）**：導入 `daily_quotes`、`index_components(IX0001/IX0043)`、`snapshots`（台股＋美股＋指數）、`kbars` 快取與 DuckDB `time_bucket` 多週期 K 線。
4. **Phase C（零流量即時串流）**：整合 `subscribe`（台股整股/零股、美股、即時 1m KBar、自算指數與產業貢獻）及 `subscribe_scanner` 全市場訊號牆，嚴守 200 訂閱上限與單連線管理。
