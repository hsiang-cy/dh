# Dahow 共用桌面前端 (`web-ui/`)

React 19 + Meta Astryx (`0.7.31`) + Tailwind v4 + Vite 8 + TypeScript 共用桌面前端，同一份產物可無縫運行於 **Tauri v2 (`tauri/`)**、**CEF Chromium (`cef/`)** 與 **瀏覽器開發模式**。

## 核心規範
- **嚴格唯讀**：僅提供永豐金 Shioaji 1.8.1 唯讀查詢與零流量 SSE 串流檢視，無任何下單／委託操作按鈕。
- **台股色彩語意**：全站統一遵循**紅漲／紅賺、綠跌／綠賠**。
- **全面排除勝率指標**：所有 KPI、圖表、表格與 10 組 DuckDB SQL 範本皆不含勝率欄位。
- **跨平台適配 (`src/lib/platform.ts`)**：
  - **Tauri v2**：偵測 `window.__TAURI_INTERNALS__`，呼叫 `get_backend_config`、`restart_backend` 與原生 `save_csv_file`。
  - **CEF**：自動解析 URL `?token=`、`window.__DAHOW_CONFIG__` 或同源 `/api/bootstrap`。
  - **瀏覽器開發模式**：透過 `VITE_BACKEND_URL` 或 Vite `/api` 代理連線本機後端。

## 指令
```powershell
pnpm install
pnpm run dev                 # 開發伺服器 (http://localhost:5173)
pnpm exec tsc --noEmit       # TypeScript 型別檢查
pnpm run build               # 建置至 dist/
pnpm exec astryx doctor --built .  # Astryx 元件與樣式稽核
```
