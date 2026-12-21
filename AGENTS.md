# Dahow 專案開發規範（AGENTS.md）

本文件為所有在 `Dahow` 工作區協作之 AI Agent 與開發者的共用規範。

---

## 1. 版本控制規範（Jujutsu / `jj`）

- **使用 `jj` 作為版本控制**：本專案為 `jj` + Git colocated 儲存庫（`.jj/` 與 `.git/` 位於根目錄），所有狀態查詢、檢視差異、提交、分支與合併操作優先使用 **`jj`**，並遵循本專案 `.agents/skills/jujutsu-workflow/` 中的最佳實踐。
- **每完成一小步驟就先提交**：
  - 每次完成一個獨立且可驗證的小步驟（例如：新增/修改一個模組、修完一組 lint/type 檢查、完成一項測試、更新設定或文件），**立刻執行 `jj commit -m "<type>(<scope>): <簡潔說明>"`**，不要把大量跨功能修改堆在同一個未提交工作副本中。
  - 建議採用語意化前綴：`feat`、`fix`、`refactor`、`chore`、`docs`、`test`。
- **Agent 非互動安全原則**：
  - 永遠使用非互動參數（例如 `jj commit -m "..."`、`jj describe -m "..."`、`jj --no-pager log`），禁止執行會開啟互動式 TUI 或編輯器的指令（如未帶 `-m` 的 `jj describe`、`jj diffedit`、`jj split -i`）。
  - 並行開發多條功能線時，善用 `jj bookmark` 與獨立工作區，最後以 `jj` 多親代合併（megamerge）整合；出錯時優先使用 `jj op log` / `jj undo` 安全復原。

---

## 2. 嚴格業務與安全紅線

1. **永豐金 Shioaji 嚴格唯讀**：
   - 嚴禁呼叫任何交易或憑證啟用介面（`place_order`、`update_order`、`cancel_order`、`activate_ca`）。
   - 登入一律設定 `subscribe_trade=False`，且在 `finally` 中確保呼叫 `api.logout()`。
   - 遵守官方限流與額度規範（帳務查詢 25 req / 5s、每日查詢流量 500 MB、損益區間單次 `<= 360` 天分段）。
2. **機密與個資保護**：
   - API 金鑰僅放於本地 `.env`，一律透過 `uv run --env-file ...` 載入，不引入 `python-dotenv`。
   - 嚴禁將 `.env`、`*.pfx`、`*.db`、`*.log` 或個人帳號／金鑰寫入版控、程式碼或輸出日誌。
3. **全面排除「勝率（win rate）」**：
   - 所有前端介面、KPI 卡片、後端 API、DuckDB 視圖與 SQL Presets 皆**不得**出現「勝率」或 `win_rate` 欄位。
4. **台股視覺語意**：
   - 全站統一採用台股慣例：**紅漲／紅賺、綠跌／綠賠**。

---

## 3. 工作區架構與開發準則

| 目錄 | 技術棧 | 品質檢查要求 |
| :--- | :--- | :--- |
| `flet/` | Python 3.14 + Flet 1.1.4 + Shioaji 1.8.1 + SQLite + DuckDB 2.0+ | `uv run ruff check`、`uv run ruff format --check`、`uv run ty check`（嚴格模式 0 錯誤） |
| `backend/` | 共用 Python 3.14 FastAPI/SSE 唯讀後端（Shioaji + SQLite WAL + DuckDB 2.0+） | 嚴格 `ruff` + `ty` + 離線測試通過 |
| `web-ui/` | React 19 + Astryx (`@astryxdesign/core`) + Tailwind v4 + Vite 8 | `pnpm exec tsc --noEmit`、`pnpm run build`、`pnpm exec astryx doctor --built .` 0 失敗 |
| `tauri/` | Tauri v2 + WebView2 桌面殼層（載入 `web-ui/`） | `cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo build` |
| `cef/` | 獨立 Rust CEF (`cef-rs`) Chromium 桌面殼層（載入 `web-ui/`） | `cef/build.ps1`、`cargo clippy` |
| `Dioxus/` | 無 WebView 的 Dioxus Native (`0.7.10`, Blitz + WGPU) 原生應用 | `cargo clippy --all-targets -- -D warnings`、`cargo build`、確認零 WebView 依賴 |

詳細規格請參閱：
- `docs/shioaji_readonly_spec.md`（Shioaji 1.8.1 唯讀 API、SQLite Schema、DuckDB 視圖與 8 頁籤功能規格）
- `docs/multi_framework_plan.md`（工具鏈稽核、Astryx 設定與多框架共用後端契約）
