# Dahow Tauri 本機 API 能力清單

本文件盤點**目前精簡後 Tauri 應用**實際暴露與呼叫的介面。既有文件已有較舊、且範圍更大的契約，因此這裡不重複抄寫那些全文：

- Shioaji 1.8.1 官方唯讀能力：[`docs/shioaji_readonly_spec.md`](shioaji_readonly_spec.md) 第 5 節
- 舊版 8 頁籤共用 REST/SSE 契約：[`docs/multi_framework_plan.md`](multi_framework_plan.md) 第 8 節

舊契約仍可對照欄位，但**不能**代表精簡後 UI 還在使用哪些路徑。即時路由以 `tauri/src-tauri/src/server.rs` 的 `build_router` 為準。

所有 `/api/*` 綁在 `127.0.0.1`。除 `GET /api/health` 外，其餘請求需帶 `X-Dahow-Token`（SSE 也可用 query `token`）。回應不含勝率。後端維持唯讀，沒有下單、改單、刪單或憑證啟用介面。

---

## 1. 精簡後 UI 實際使用

精簡後導覽只剩「持股」與「個股交易紀錄」。同步、健康檢查與重啟後端屬於這兩個畫面的作業能力。

### 1.1 Tauri IPC

| 指令 | 用途 |
|---|---|
| `get_backend_config` | 前端取得本機 `baseUrl`、token、後端狀態 |
| `restart_backend` | 重啟內嵌 axum 後端 |

`save_csv_file` 仍暴露，但精簡後持股頁已不再呼叫。

### 1.2 本機 REST / SSE（精簡 UI 會打）

| Method & Endpoint | 用途 | 精簡 UI 用法 |
|---|---|---|
| `GET /api/health` | 健康檢查、DuckDB / Shioaji 版本、`read_only` | 啟動與重連 |
| `GET /api/meta` | 快取統計、流量配額、市場時段、餘額快取 | 頂欄流量與交割餘額 |
| `POST /api/sync/jobs` | 啟動增量同步 | 同步面板；目前只送 `realized`、`summary`、`positions`、`trading_limits` |
| `DELETE /api/sync/jobs/{job_id}` | 中止同步 | 同步面板 |
| `GET /api/sync/jobs/{job_id}/events` | SSE 同步進度 | 同步面板 |
| `POST /api/cache/clear` | 清除本地 SQLite 快取（需 `confirm: true`） | 同步面板 |
| `GET /api/positions` | 現有持股 | 持股頁。Query：`keyword`。回傳 `positions[]`（含 `total_cost`、`pnl`、`total_ex_dividends`、`lots`）與 `settlements` |
| `GET /api/symbols/{code}/trades` | 單一標的全部交易紀錄 | 個股交易紀錄頁。合併仍持有買進、已平倉買進、賣出 |

持股頁顯示取得成本、目前損益、已領股利。個股交易紀錄頁可用持股代碼或手動輸入代碼查詢。損益顏色沿用紅賺綠賠。

### 1.3 同步仍會呼叫的 Shioaji 唯讀 HTTP

精簡 UI 預設同步範圍仍會用到：

| Shioaji 路徑 | 用途 |
|---|---|
| `GET /api/v1/health` | 等待本機 `shioaji.exe server` 就緒 |
| `GET /api/v1/auth/accounts` | 取得唯讀帳號 |
| `GET /api/v1/auth/usage` | 每日查詢流量 |
| `POST /api/v1/portfolio/account_balance` | 帳戶餘額 |
| `POST /api/v1/portfolio/position_unit` | 現股持股 |
| `POST /api/v1/portfolio/position_detail` | 分批買進與除權息 |
| `POST /api/v1/portfolio/settlements` | 交割款（持股同步一併寫入快取） |
| `POST /api/v1/portfolio/trading_limits` | 交易額度快取 |
| `POST /api/v1/portfolio/profit_loss` | 已實現賣出 |
| `POST /api/v1/portfolio/profit_loss_detail` | 賣出對應的買進明細 |
| `POST /api/v1/portfolio/profitloss_sum` | 已實現彙總 |

登入由 `shioaji.exe server --production --no-open` 處理。本專案不呼叫下單相關介面。

---

## 2. 後端仍暴露、精簡 UI 已不再使用

這些路由還在 `build_router`，舊頁籤原始碼也還在 `tauri/src/tabs/`，但 `App.tsx` 已不再掛載那些頁面。

### 2.1 系統

| Method & Endpoint | 能力 |
|---|---|
| `GET /api/usage` | 查詢流量；Query `refresh` |
| `GET /api/sync/jobs/{job_id}` | 讀取單一同步工作狀態 |

### 2.2 舊總覽與帳務頁

| Method & Endpoint | 能力 |
|---|---|
| `GET /api/overview/kpis` | 總覽 KPI |
| `GET /api/overview/monthly` | 月度已實現損益 |
| `GET /api/overview/symbols` | 各標的已實現排行 |
| `GET /api/overview/net-worth` | 歷史淨值 |
| `GET /api/account/balance` | 最新帳戶餘額 |
| `GET /api/account/settlements` | T / T+1 / T+2 交割款 |
| `GET /api/account/trading-limits` | 電子／融資／融券額度；Query `refresh` |

### 2.3 舊已實現損益頁與持股附加分析

| Method & Endpoint | 能力 |
|---|---|
| `GET /api/realized` | 已實現列表；篩選、排序、分頁 |
| `GET /api/realized/{pl_id}/details` | 單筆已實現的買進配對 |
| `GET /api/realized/summary` | 官方已實現彙總 |
| `GET /api/positions/dca-vs-lot` | 零股／定額與整張比較 |

個股交易紀錄改走 `GET /api/symbols/{code}/trades`，不再經由舊已實現頁。

### 2.4 行情、自選、合約、K 線

| Method & Endpoint | 能力 |
|---|---|
| `GET /api/market/scanners` | 市場排行 |
| `GET /api/market/daily-quotes` | 全市場日行情 |
| `POST /api/market/snapshots/refresh` | 更新快照 |
| `GET /api/watchlists` | 列出本地自選 |
| `POST /api/watchlists` | 新增自選群組 |
| `PATCH /api/watchlists/{watchlist_id}` | 重新命名自選群組 |
| `DELETE /api/watchlists/{watchlist_id}` | 刪除自選群組 |
| `POST /api/watchlists/{watchlist_id}/items` | 加入自選標的 |
| `DELETE /api/watchlists/{watchlist_id}/items/{code}` | 移除自選標的 |
| `GET /api/contracts/search` | 搜尋合約 |
| `GET /api/contracts/{region}/{code}/info` | 合約規格 |
| `GET /api/market/kbars` | K 線 |
| `GET /api/market/ticks` | 單日逐筆 |

### 2.5 風控、串流、SQL

| Method & Endpoint | 能力 |
|---|---|
| `GET /api/market/index-components/{index_code}` | 指數成分與產業權重 |
| `GET /api/risk/radar` | 持股／自選風險雷達 |
| `GET /api/risk/punish` | 處置股 |
| `GET /api/risk/notice` | 注意股 |
| `GET /api/risk/credit` | 資券與券源快取 |
| `POST /api/risk/credit/refresh` | 更新指定代碼資券 |
| `GET /api/stream/subscriptions` | 讀取目前訂閱 |
| `POST /api/stream/subscriptions` | 設定零流量訂閱 |
| `DELETE /api/stream/subscriptions` | 清除訂閱 |
| `GET /api/stream/events` | SSE 即時事件 |
| `GET /api/stream/quotes` | SSE 報價 |
| `GET /api/sql/presets` | DuckDB 唯讀範本 |
| `POST /api/sql/query` | 執行唯讀 SQL |

### 2.6 後端仍具備、但精簡同步面板不再勾選的 Shioaji 能力

若同步請求仍帶舊 `scopes`，引擎仍可呼叫：

| Shioaji 路徑 | 用途 |
|---|---|
| `GET /api/v1/data/contracts/{code}` | 合約 |
| `GET /api/v1/data/contracts/{code}/info` | 合約資訊 |
| `POST /api/v1/data/snapshots` | 快照 |
| `POST /api/v1/data/daily_quotes` | 日行情 |
| `POST /api/v1/data/kbars` | K 線 |
| `POST /api/v1/data/ticks` | Ticks |
| `POST /api/v1/data/scanner` | 排行 |
| `POST /api/v1/data/credit_enquire` | 資券 |
| `POST /api/v1/data/short_stock_sources` | 券源 |
| `GET /api/v1/data/regulatory_notice` | 注意股 |
| `GET /api/v1/data/regulatory_punish` | 處置股 |
| `POST /api/v1/data/index_components` | 指數成分 |
| `POST /api/v1/stream/subscribe` 與其餘 subscribe / unsubscribe | 即時串流 |
| `GET /api/v1/stream/data` | 聚合 SSE |

前端 `tauri/src/lib/api.ts` 仍保留上述舊 REST 方法，方便之後若要恢復頁面；目前畫面不會呼叫它們。
