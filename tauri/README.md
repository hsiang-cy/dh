# Dahow — 獨立 Tauri v2 + 純 Rust 後端桌面應用 (`tauri/`)

使用 **Tauri v2 (`2.13.1`)** + **React 19 / Meta Astryx (`0.7.31`)** + **內嵌純 Rust 後端（`axum` + `rusqlite` + DuckDB `2.0.1` + 唯讀 `shioaji.exe server`）** 打造的獨立自足永豐金證券唯讀分析桌面應用，**完全不依賴 Python 或外部 `backend/`**。

## 架構與職責

- **前端 (`src/`、`vite.config.ts`、`src-tauri/tauri.conf.json`)**
  - React 19 + Astryx 設計系統 + Tailwind v4 + ECharts + Lightweight Charts，完整 8 大頁籤（零勝率、台股紅漲綠跌）。
  - 開發模式 (`devUrl`)：`http://localhost:5173`（`beforeDevCommand`: `pnpm run dev`）
  - 建置產物 (`frontendDist`)：`../dist`（`beforeBuildCommand`: `pnpm run build`）
- **純 Rust 內嵌後端 (`src-tauri/src/`)**
  - `server.rs` + `backend.rs`：於同一行程內啟動本機 `axum` HTTP/SSE 伺服器（`127.0.0.1:0` + 隨機 `X-Dahow-Token`），透過 Tauri IPC `get_backend_config` 注入前端。
  - `storage.rs`：`rusqlite`（bundled）管理獨立 SQLite WAL 資料庫 `tauri/data/dahow.db`（25 張核心與擴充資料表）。
  - `analytics.rs`：DuckDB `2.0.1`（動態連結 `../tools/duckdb/duckdb.dll`，由 `build.rs` 自動複製至執行檔旁）以 `READ_ONLY` 模式掛載 SQLite，提供 4 大分析視圖與 10 組無勝率 SQL 範本。
  - `shioaji.rs`：按需啟動官方獨立執行檔 `../tools/shioaji.exe server start --production --no-open`（讀取根目錄 `.env` 唯讀金鑰，並以 Windows Job Object 確保結束時零殘留行程）；無金鑰時自動降級離線模式。
  - `sync_engine.rs` / `stream_hub.rs`：背景增量同步（360 天分段、SSE 進度）與零流量 SSE 即時串流（上限 200 檔）。
- **IPC 指令 (`src-tauri/src/commands.rs`)**
  - `get_backend_config()` / `restart_backend()` / `save_csv_file()`（原生儲存對話框 + UTF-8 BOM）。

## 環境變數覆寫（選用）

| 環境變數 | 說明 |
|---|---|
| `DAHOW_DB_PATH` | 指定 SQLite 資料庫路徑（預設 `tauri/data/dahow.db`） |
| `DAHOW_ENV_FILE` | 指定 `.env` 檔案路徑（預設讀取專案根目錄 `.env`） |
| `DAHOW_SHIOAJI_BIN` | 指定 `shioaji.exe` 執行檔路徑（預設 `../tools/shioaji.exe`） |
| `DAHOW_BACKEND_URL` | 若欲改連外部後端位址時可覆寫（停用內嵌伺服器） |
| `DAHOW_BACKEND_TOKEN` | 搭配 `DAHOW_BACKEND_URL` 使用之 `X-Dahow-Token` |

## 開發與建置（Windows PowerShell 5.1）

```powershell
Set-Location C:\Users\sean2\Desktop\vb\Dahow\tauri

# 前端檢查與建置
pnpm install
pnpm exec tsc --noEmit
pnpm run build
pnpm exec astryx doctor --built .

# 開發模式（自動啟動 Vite + Tauri 視窗與內嵌純 Rust 後端）
pnpm run tauri:dev

# Rust 後端檢查、測試與建置
Set-Location src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --features tauri/custom-protocol
# 直接啟動編譯後桌面應用
.\target\debug\dahow-tauri.exe
```
