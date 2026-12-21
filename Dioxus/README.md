# Dahow — 獨立 Dioxus Native 0.7 無 WebView + 純 Rust 後端桌面應用 (`Dioxus/`)

以純 Rust **Dioxus Native `0.7.10`**（`Blitz` + `WGPU` + `Vello` + `usvg`）與**內嵌純 Rust 後端（`axum` + `rusqlite` + DuckDB `2.0.1` + 唯讀 `shioaji.exe server`）** 建置的獨立自足永豐金證券唯讀交易與行情分析桌面應用，**完全不依賴 WebView / WebView2 / `wry` / Chromium，也不依賴 Python 或外部 `backend/`**。

## 核心設計規範
- **無 WebView 原生渲染**：僅使用 `dioxus = { version = "0.7.10", features = ["native"] }`，透過 GPU（DX12 / Vulkan）直接繪製 UI 與純 Rust 內聯 `<svg>` 金融圖表。
- **獨立純 Rust 後端**：與 `tauri/` 完全隔離，各自維護獨立的 SQLite WAL 資料庫（`Dioxus/data/dahow.db`）、DuckDB `2.0.1` 分析引擎與 `shioaji.exe` 唯讀連線生命週期。
- **嚴格唯讀（Read-Only Only）**：介面與後端絕不包含下單、改單、刪單或憑證啟用操作。
- **全面排除勝率指標**：8 大頁籤、所有 KPI 卡片、排行表與 10 組 DuckDB 2.0.1 SQL 範本皆不含任何勝率欄位。
- **台股色彩語意**：統一採用**紅漲／紅賺、綠跌／綠賠**。

## 8 大統一頁籤
1. **總覽**：帳戶 KPI 卡片（不含勝率）、月度損益與累計走勢純 SVG 長條折線圖、標的損益排行與資產淨值快照。
2. **已實現損益**：日期／關鍵字／獲利或虧損篩選、排序、分頁、展開買入配對明細、官方彙總對帳與 UTF-8 BOM CSV 匯出。
3. **持股與交割**：精確股數現股庫存（含零股／定期定額）、展開分批買入成本與除息、零股 vs 整張比較、T+0/T+1/T+2 交割款與盤中交易額度。
4. **市場掃描與自選**：SQLite 本地自選群組 CRUD + 單鍵批次快照、6 大市場掃描排行榜、全市場 2,000+ 檔盤後日行情條件篩選。
5. **個股行情與 K 線**：台股／美股／指數（`IX0001`、`NDX`）商品搜尋、快照與規格卡、純 SVG K 線蠟燭＋成交量＋VWAP 圖、單日歷史 Ticks 檢視器。
6. **籌碼與風控**：持股／自選監理風險雷達、全市場處置股與注意股、資券餘額與或有券源批次更新、`IX0001`/`IX0043` 32 產業權重橫向 SVG 長條圖與權值貢獻排行。
7. **即時串流**：零流量消耗 SSE 即時成交、五檔、盤中零股、即時 1 分 K、自算指數與異動訊號牆，支援訂閱上限 200 控管與一鍵退訂。
8. **SQL 工作台**：唯讀 DuckDB 2.0.1 SQL 編輯器、10 組內建分析範本、Tables/Views 瀏覽與結果 CSV 匯出。

## 建置與執行（Windows PowerShell 5.1）

```powershell
Set-Location C:\Users\sean2\Desktop\vb\Dahow\Dioxus

# 檢查、測試與建置（build.rs 會自動複製 ../tools/duckdb/duckdb.dll 至 target 目錄）
cargo clippy --all-targets -- -D warnings
cargo test
cargo build

# 直接啟動（零 Python、零 WebView，關閉視窗時由 Windows Job Object 回收 shioaji.exe）
.\target\debug\dahow-dioxus.exe
```

### 選用環境變數
- `DAHOW_DB_PATH`：覆寫 SQLite 資料庫路徑（預設 `Dioxus/data/dahow.db`）。
- `DAHOW_ENV_FILE`：覆寫 `.env` 檔案路徑（預設讀取專案根目錄 `.env`）。
- `DAHOW_SHIOAJI_BIN`：覆寫 `shioaji.exe` 執行檔路徑（預設 `../tools/shioaji.exe`）。
- `DAHOW_BACKEND_URL` / `DAHOW_BACKEND_TOKEN`：若欲改連外部後端時可覆寫。

## 模組結構
- `src/main.rs`：Dioxus Native 視窗初始化、內嵌純 Rust 後端生命週期、側邊欄增量同步／500MB 配額條與 8 頁籤框架。
- `src/backend_proc.rs`：啟動同行程純 Rust 後端（並透過 `Drop` 守衛與 Windows Job Object 回收託管的 `shioaji.exe`）。
- `src/backend/`：完整獨立純 Rust 後端（`mod.rs`、`storage.rs`、`analytics.rs`、`shioaji.rs`、`sync_engine.rs`、`stream_hub.rs`、`server.rs`、`tests.rs`）。
- `src/api.rs`、`src/charts.rs`、`src/format.rs`、`src/views/*.rs`：型別化客戶端、純 Rust SVG 圖表、台股格式化／CSV 匯出與 8 大頁籤視圖。
