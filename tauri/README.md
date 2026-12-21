# Dahow — Tauri v2 桌面殼層 (`tauri/`)

使用 **Tauri v2 (`2.13.1`)** + Windows **Edge WebView2** 打造的輕量級桌面外殼，掛載共用的 `../web-ui`（React 19 + Astryx 設計系統），並自動管理共用的 Python 唯讀後端服務（`../backend`）。

## 架構與職責

- **前端載入 (`src-tauri/tauri.conf.json`)**
  - 開發模式 (`devUrl`)：`http://localhost:5173`（`beforeDevCommand`: `pnpm --dir ../web-ui dev`）
  - 建置產物 (`frontendDist`)：`../../web-ui/dist`（相對於 `src-tauri/`；`beforeBuildCommand`: `pnpm --dir ../web-ui build`）
- **共用後端生命週期 (`src-tauri/src/backend.rs`、`job_object.rs`)**
  - 啟動時自動探索 `../backend`（或透過 `DAHOW_BACKEND_DIR` 覆寫），以隱藏視窗（Windows `CREATE_NO_WINDOW`）啟動：
    ```powershell
    uv run --project <backend_dir> [--env-file <flet_env>] python -m dahow_backend --host 127.0.0.1 --port 0 --db-path <dahow_db>
    ```
  - 僅在 `.env` 實際存在時才附加 `--env-file`，確保無金鑰離線模式亦可正常啟動。
  - 解析後端 stdout 啟動 JSON 行 `{"port": ..., "token": "..."}`，並輪詢 `/api/health` 確認服務就緒後注入 Tauri 狀態。
  - Windows 上透過 **Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)** 搭配 `RunEvent::Exit` 與 `Drop` 守衛，確保視窗關閉或異常終止時徹底回收 `uv` 與 Python 子行程，不殘留孤兒行程。
- **IPC 指令 (`src-tauri/src/commands.rs`)**
  - `get_backend_config() -> { baseUrl: string, token: string, status: string }`
  - `restart_backend() -> { baseUrl: string, token: string, status: string }`
  - `save_csv_file(filename: string, content: string) -> string | null`（透過 `tauri-plugin-dialog` 開啟原生儲存對話框，並自動寫入單一 UTF-8 BOM 以相容 Windows Excel）

## 環境變數覆寫（選用）

| 環境變數 | 說明 |
|---|---|
| `DAHOW_BACKEND_URL` | 連線至已於外部啟動的後端位址（如 `http://127.0.0.1:8765`），停用自動啟動子行程 |
| `DAHOW_BACKEND_TOKEN` | 搭配 `DAHOW_BACKEND_URL` 使用之 `X-Dahow-Token` |
| `DAHOW_BACKEND_DIR` | 指定 `backend/` 專案目錄路徑 |
| `DAHOW_ENV_FILE` | 指定 `.env` 檔案路徑（預設自動偵測 `../flet/.env`） |
| `DAHOW_DB_PATH` | 指定 SQLite 資料庫路徑（預設 `../flet/data/dahow.db`） |
| `DAHOW_BACKEND_PORT` | 指定固定監聽埠號（預設 `0` 為系統動態配置） |
| `DAHOW_UV_PATH` | 指定 `uv` 執行檔路徑（預設 `uv`） |

## 開發與建置（Windows PowerShell 5.1）

```powershell
# 1. 安裝前端與 Tauri CLI 依賴
cd C:\Users\sean2\Desktop\vb\Dahow\web-ui
pnpm install

cd C:\Users\sean2\Desktop\vb\Dahow\tauri
pnpm install

# 2. 開發模式（自動啟動 Vite 開發伺服器與 Tauri 視窗）
pnpm run dev

# 3. 正式建置（先建置 ../web-ui/dist 再打包 Tauri 執行檔）
pnpm run build
```

## 僅檢查 Rust 端

```powershell
cd C:\Users\sean2\Desktop\vb\Dahow\tauri\src-tauri
cargo test
cargo clippy --all-targets
cargo build
```
