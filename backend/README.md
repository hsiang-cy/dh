# Dahow Shared Read-Only Backend (`backend/`)

共用 Python 3.14 本機唯讀後端服務（Shioaji 1.8.1 + SQLite WAL + DuckDB 2.0.1 + FastAPI + SSE），統一服務 `flet/`、`web-ui/`、`tauri/`、`cef/` 與 `Dioxus/`。

## 安全與分析原則

- **嚴格唯讀 Shioaji**：永遠不呼叫下單、改單、刪單、憑證啟用、圈存或自選寫入；登入強制 `subscribe_trade=False`，結束於 `finally`/shutdown 呼叫 `api.logout()`。
- **全面排除勝率（Win Rate）**：所有 KPI、DuckDB Views、10 組 SQL Presets 與 API 回應皆不含勝率指標。
- **金鑰保護**：透過 `uv run --env-file ...` 載入環境變數，不引入 dotenv 套件，絕不於日誌或回應輸出金鑰與個人帳號。
- **僅綁定本機**：僅監聽 `127.0.0.1` / `localhost`，預設啟用隨機 `X-Dahow-Token` 驗證。

## 啟動方式

```powershell
# 離線啟動（純 SQLite + DuckDB，0 次 API 呼叫）
uv run --project backend python -m dahow_backend --host 127.0.0.1 --port 0 --db-path flet/data/dahow.db

# 含唯讀 Shioaji 金鑰啟動
uv run --project backend --env-file flet/.env python -m dahow_backend --host 127.0.0.1 --port 0 --db-path flet/data/dahow.db

# 同時託管編譯後的 web-ui/dist（供 CEF 或瀏覽器單一來源載入）
uv run --project backend --env-file flet/.env python -m dahow_backend --host 127.0.0.1 --port 0 --db-path flet/data/dahow.db --static-dir web-ui/dist
```

啟動後會於 `stdout` 輸出單行 JSON 供桌面殼層解析：

```json
{"port": 54321, "token": "<random-token>"}
```

## 開發檢查與測試

```powershell
Set-Location backend
uv run ruff check
uv run ruff format --check
uv run ty check
uv run pytest
```
