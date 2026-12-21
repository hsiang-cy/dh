# Dahow — 永豐金交易歷史分析桌面工具

基於 **Shioaji（唯讀模式）+ Flet 1.x（Flutter Python 綁定）+ SQLite 增量快取 + DuckDB 2.0+ 分析引擎** 的桌面工具，風格沿用 `../逢甲圖書館/fcu_search` 與 `../PDF/pdf`。

## 功能特色
- **唯讀安全設計**：僅查詢帳務與標的名稱（`subscribe_trade=False`），絕不送出委託單；搭配無「交易」權限 API Key 即可完整運作。
- **SQLite 本地增量快取（`data/dahow.db`）**：
  - 自動記錄已同步日期區間，超過 12 個月自動分段抓取（符合 Shioaji API 上限），重查歷史區間直接命中快取（0 次 API 呼叫）。
  - 逐筆買入明細與股票中文名稱皆快取去重，並節流遵守永豐金 5 秒 25 次帳務查詢限制。
  - 啟動工具時直接從本地 SQLite 離線載入，無須每次重新連線。
- **DuckDB 2.0+ 資料分析引擎**：直接以 `ATTACH ... (TYPE sqlite, READ_ONLY)` 掛載 SQLite，提供總覽 KPI、月度損益累計走勢、標的損益排行、持有天數統計，以及內建唯讀 SQL 分析台與預設分析範本。
- **匯出 CSV**：支援 `utf-8-sig` 編碼（Excel 開啟中文不亂碼），可匯出已實現明細、持股買入明細或自訂 DuckDB SQL 結果。

## 使用方式

先在專案根目錄準備 `.env`：
```env
SJ_API_KEY=你的API_KEY
SJ_SEC_KEY=你的SECRET_KEY
```

### 啟動桌面 App
```powershell
uv run --env-file .env python src/app.py
```

### 網頁預覽模式（除錯 / 瀏覽器檢視）
```powershell
uv run --env-file .env flet run --web --port 8550 src/app.py
```

### 命令列快速查詢
```powershell
uv run --env-file .env python src/history.py --start 2026-01-01 --end 2026-12-21
```

## 專案結構
- `src/app.py`：Flet 1.x 桌面介面（總覽 / 已實現 / 持股 / DuckDB SQL）
- `src/storage.py`：SQLite 本地快取 Schema、區間缺口計算與去重寫入
- `src/shioaji_client.py`：Shioaji 唯讀增量同步用戶端（含節流與中止機制）
- `src/analytics.py`：DuckDB 2.0+ 唯讀分析視圖、統計查詢與內建 SQL 範本
- `src/history.py`：命令列查詢腳本
- `data/dahow.db`：本地 SQLite 快取（已加入 `.gitignore`，不會進版控）
