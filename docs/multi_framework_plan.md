# Dahow 多框架桌面架構、工具鏈稽核與 Astryx 建置藍圖

> **文件範圍**：本藍圖涵蓋工作區 `C:\Users\sean2\Desktop\vb\Dahow`（Windows / PowerShell 5.1）之工具鏈稽核、Meta **Astryx** React 19 UI 與 Agent Skills 安裝驗證、**Dioxus Native**（Blitz + WGPU）實測編譯報告、**Tauri v2** 與 **CEF** 桌面殼層評估，以及統一服務 **Flet / CEF / Tauri / Dioxus** 四大前端的共用本機後端架構與 REST/SSE 介面契約。
>
> **對齊規範**：資料模型、SQLite 擴充表、DuckDB 2.0+ 分析視圖與 8 大功能頁籤全面對齊 [docs/shioaji_readonly_spec.md](shioaji_readonly_spec.md)。
>
> **嚴格全域約束**：
> 1. **永豐金 Shioaji 1.8.1 嚴格唯讀**：絕不呼叫 `place_order`、`update_order`、`cancel_order`、`activate_ca`，`subscribe_trade=False`，結束必呼 `api.logout()`。
> 2. **全面排除「勝率（win rate）」**：四套前端、所有 KPI、SQL Presets 與 API 回應皆**不得**包含勝率欄位或顯示。
> 3. **台股色彩語意**：全站統一遵循**紅漲／紅賺、綠跌／綠賠**。
> 4. **金鑰管理**：沿用 `flet/.env` 與 `uv run --env-file`，絕不將 API Key/Secret 或帳號寫入程式、日誌或前端設定。

---

## 1. 工作區總覽與建議目錄結構

目前根目錄已建立四大前端資料夾：`flet/`、`cef/`、`tauri/`、`Dioxus/`（空目錄已就緒）。為避免四套 UI 重複實作 Shioaji 同步、SQLite 快取與 DuckDB 2.0+ 查詢，並讓同樣使用 **React 19 + Astryx** 的 `cef/` 與 `tauri/` 共享 UI 程式碼，建議最終工作區布局如下：

```text
C:\Users\sean2\Desktop\vb\Dahow\
├── backend/                 # [建議新增] 共用 Python 3.14 唯讀後端服務 (Shioaji 1.8.1 + SQLite WAL + DuckDB 2.0.1 + FastAPI/SSE)
├── web-ui/                  # [建議新增] 共用 React 19 + Astryx 0.7.31 + Tailwind v4 + Vite 8 前端（供 tauri/ 與 cef/ 共同掛載）
├── flet/                    # Python + Flet 1.1.4 桌面前端（現有專案，嚴格 ruff + ty）
├── tauri/                   # Tauri v2 (2.13.1) + WebView2 輕量 Rust 殼層（載入 web-ui/）
├── cef/                     # 獨立 Rust CEF (cef-rs 158.1.1) Chromium 158 殼層（載入 web-ui/）
├── Dioxus/                  # 純 Rust Dioxus Native 0.7.10 (Blitz + WGPU/Vello) 無 WebView 原生視窗
├── data/                    # 統一資料目錄（或透過 DAHOW_DB_PATH 指向 flet/data/dahow.db）
└── docs/
    ├── shioaji_readonly_spec.md
    └── multi_framework_plan.md   # 本文件
```

> **共用 vs 獨立選擇說明**：若希望 `cef/` 與 `tauri/` 維持單一 React + Astryx 原始碼（零重複開發、8 頁籤同步更新），建議抽成 `web-ui/`（由 `tauri/` 與 `cef/` 各自透過薄型 `PlatformAdapter` 載入其 Vite 產物）；若需完全獨立部署，也可將 `web-ui/` 作為 pnpm workspace 套件引入兩側。

---

## 2. Windows 本機工具鏈稽核報告

以下於 **2026-12-21** 在本機實測稽核（OS: Windows, Shell: Windows PowerShell 5.1）：

| 類別 | 工具 | 狀態 | 實測版本 | 路徑 / 備註 |
|---|---|---|---|---|
| **JS / TS** | `node` | ✅ 已安裝 | `v26.5.0` | `C:\Program Files\nodejs\node.exe`（滿足 Astryx `>=22.13.0`） |
| **JS / TS** | `npm` / `npx` | ✅ 已安裝 | `12.2.3` | `C:\Program Files\nodejs\npm.ps1` |
| **JS / TS** | `pnpm` | ✅ 已安裝 | `12.23.0` | `C:\Users\sean2\AppData\Roaming\npm\pnpm.ps1`（注意 v12 `allowBuilds` 規範） |
| **JS / TS** | `bun` | ✅ 已安裝 | `1.3.14` | `C:\Users\sean2\.bun\bin\bun.exe` |
| **Astryx** | `astryx` CLI | ✅ 已安裝 | `0.7.31` | `C:\Users\sean2\AppData\Roaming\npm\astryx.ps1`（本次已全域安裝） |
| **Astryx** | Agent Skills | ✅ 已安裝 | `0.7.31` | `C:\Users\sean2\.agents\skills\astryx\SKILL.md` & `\.claude\skills\astryx\SKILL.md` |
| **Rust** | `rustc` / `cargo` | ✅ 已安裝 | `1.100.0` | `C:\Users\sean2\.cargo\bin\`，預設目標 `stable-x86_64-pc-windows-msvc`（另含 `gnu`） |
| **Rust** | `rustup` | ✅ 已安裝 | `1.29.3` | 含 `clippy`、`rustfmt`、`rust-analyzer` |
| **Rust CLI** | `dx` (`dioxus-cli`) | ⚠️ 未安裝 | 最新穩定 `0.7.12` | 非編譯必需（`cargo run` 可直接跑）；如需熱重載可裝 `cargo install dioxus-cli@0.7.12` |
| **Rust CLI** | `cargo-tauri` | ⚠️ 未安裝 | 最新穩定 `2.13.1` | 建議透過專案 `pnpm add -D @tauri-apps/cli@2.13.1` 執行，無須全域編譯 |
| **C/C++** | MSVC `cl.exe` / `link.exe` | ✅ 已安裝（VS BuildTools） | `14.44.35207` | `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\14.44.35207\bin\Hostx64\x64\` |
| **C/C++** | Windows 10/11 SDK | ✅ 已安裝 | `10.0.26100.0` | `C:\Program Files (x86)\Windows Kits\10\{Include,Lib}\10.0.26100.0` |
| **Build** | `cmake` | ✅ 已安裝（VS 內附） | `3.31.6-msvc6` | `...\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe`（**預設不在 PATH**） |
| **Build** | `ninja` | ✅ 已安裝（VS 內附） | `1.12.1` | `...\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe`（**預設不在 PATH**） |
| **LLVM/GCC** | `clang` / `lld-link` | ✅ 已安裝 (Scoop) | `22.1.8` | `C:\Users\sean2\scoop\apps\llvm\current\bin\` |
| **LLVM/GCC** | `gcc` / `g++` | ✅ 已安裝 (Scoop) | `15.2.0` | `C:\Users\sean2\scoop\apps\gcc\current\bin\` |
| **WebView** | Edge WebView2 Runtime | ✅ 已安裝 | `159.0.4402.72` | 系統登錄檔已驗證，Tauri v2 開箱即用 |
| **GPU** | Display Adapters | ✅ 雙顯卡 | DX12 / Vulkan | `NVIDIA GeForce RTX 3050 Laptop GPU` + `Intel(R) Iris(R) Xe Graphics`（完全支援 WGPU/Vello） |
| **Python** | `uv` | ✅ 已安裝 | `0.11.24` | `C:\Users\sean2\.local\bin\uv.exe` |
| **Python** | `python` (系統 / venv) | ✅ 已安裝 | `3.13.7` / `3.14.3` | `flet/.venv` 為 Python `3.14.3`（含 `shioaji 1.8.1`, `duckdb 2.0.1`, `flet 1.1.4`, `ruff 0.17.8`, `ty 1.5.0`） |
| **DB CLI** | `duckdb` CLI | ✅ 已安裝 (Scoop) | `2.0.1` | 可直接除錯 SQLite attach 查詢 |
| **VCS** | `git` / `jj` / `gh` | ✅ 已安裝 | `2.49.0` / `0.48.0` / `2.93.0` | 皆於 PATH 就緒 |

### 關鍵環境注意事項（Windows PowerShell 5.1）
1. **VS 2022 BuildTools 偵測**：本機安裝的是 **BuildTools**（非 Community/Pro），因此 `vswhere.exe` 必須加上 `-products *` 才能查到。Rust 的 `cc-rs` / `find-msvc-tools` 會自動找到 `cl.exe` 與 `link.exe`，**Tauri 與 Dioxus Native 在一般 PowerShell 中直接 `cargo build` 即可編譯**。
2. **CEF 編譯需要 CMake + Ninja 在 PATH**：`cef-dll-sys` 的 `build.rs` 透過 `cmake` crate 呼叫 `cmake -G Ninja` 編譯 `libcef_dll_wrapper`。執行 `cef/` 建置前只需將 VS 內附的 CMake 與 Ninja 暫時加入該次 PowerShell `PATH`（詳見第 6 節），**無須額外安裝 CMake/Ninja**。

---

## 3. Astryx Design System 安裝與 React 19 + Vite 建置指南

### 3.1 專案概覽與核心套件
**Astryx**（[github.com/meta/astryx](https://github.com/meta/astryx)）是 Meta 開源的「AI-Fluent」React 19+ 設計系統，底層以 StyleX 撰寫但發布**預編譯 CSS 與 ESM 元件**，消費端**不需要** Babel/PostCSS/StyleX 編譯插件，並提供原生 Tailwind v4 token bridge、暗色模式、150+ 元件、完整頁面/區塊範本及 AI Agent CLI。

| npm 套件 | 最新穩定版 | 說明 |
|---|---|---|
| `@astryxdesign/core` | `0.7.31` | 核心元件庫、主題系統、reset/astryx/tailwind-theme CSS（Peer: `react >=19`, `react-dom >=19`, `@stylexjs/stylex ^0.19.0`） |
| `@astryxdesign/cli` | `0.7.31` | 必裝 CLI：元件文件、頁面範本、主題工具、Agent 文件初始化、`doctor` 檢查、MCP server |
| `@astryxdesign/theme-neutral` | `0.7.31` | 預設極簡主題（含 Lucide icons 與自帶 Figtree woff2 字體） |
| 其他官方主題 | `0.7.31` | `theme-butter`, `theme-chocolate`, `theme-matcha`, `theme-stone`, `theme-gothic`, `theme-y2k` |
| `@astryxdesign/charts` / `vega` | ⚠️ 僅 canary (`0.7.32-canary.*`) | `latest` 僅為 `0.0.0-bootstrap.0` 佔位包，**正式專案暫勿依賴**（見 3.5 圖表方案） |

### 3.2 已完成的全域 CLI 與 Agent Skills 安裝
已於本機執行並驗證成功：

```powershell
# 注意：npm 12 預設封鎖 postinstall，必須帶 --allow-scripts=@astryxdesign/cli 才會自動寫入全域 Agent Skills
npm install -g --allow-scripts=@astryxdesign/cli @astryxdesign/cli
```

驗證結果：
- **全域 CLI**：`C:\Users\sean2\AppData\Roaming\npm\astryx.ps1` → `astryx --version` 輸出 `0.7.31`
- **已安裝的官方 Agent Skills**：
  - `C:\Users\sean2\.agents\skills\astryx\SKILL.md`（✅ 已建立，含 `astryx-managed` 校驗碼）
  - `C:\Users\sean2\.claude\skills\astryx\SKILL.md`（✅ 已自動連結）
- **專案級初始化**：進入每個前端專案（`web-ui/` 或 `tauri/`、`cef/`）後執行 `pnpm exec astryx init`（或 `--to skills`），會自動建立專案版本鎖定的 `AGENTS.md` / `GEMINI.md`。

> **重要提醒**：未安裝 `@astryxdesign/cli` 前切勿直接跑 `npx astryx`（無 scope 的 `astryx` 是 npm 上無關套件）；永遠使用全域已裝好的 `astryx`、`pnpm exec astryx` 或 `npx @astryxdesign/cli`。

### 3.3 已驗證的 Vite 8 + React 19 + Astryx + Tailwind v4 設定

本機已於暫存沙盒完成完整實測（`pnpm install` → `astryx init` → `vite build` → `astryx doctor --built .`）：
- **Vite 建置結果**：2,521 modules，**1.94s** 完成，輸出完整 JS/CSS 與離線 Figtree `.woff2` 字體。
- **`astryx doctor --built .` 結果**：**16 pass / 0 fail**（Exit code `0`）。

#### 關鍵踩坑修復：`pnpm` v12 `ERR_PNPM_IGNORED_BUILDS`
本機為 `pnpm 12.23.0`，預設會因 `postinstall` 被阻擋而回傳退出碼 1。**務必在專案根目錄建立 `pnpm-workspace.yaml`**：

```yaml
allowBuilds:
  "@astryxdesign/cli": true
  "@astryxdesign/core": true
```

#### `package.json`（建議版本與 scripts）
```json
{
  "name": "dahow-web-ui",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "vite build",
    "preview": "vite preview",
    "astryx": "node node_modules/@astryxdesign/cli/clients/cli/bin/astryx.mjs"
  },
  "dependencies": {
    "@astryxdesign/core": "0.7.31",
    "@astryxdesign/theme-neutral": "0.7.31",
    "@stylexjs/stylex": "^0.19.2",
    "react": "^19.3.1",
    "react-dom": "^19.3.1",
    "lightweight-charts": "^5.0.0",
    "echarts": "^5.6.0"
  },
  "devDependencies": {
    "@astryxdesign/cli": "0.7.31",
    "@tailwindcss/vite": "^4.3.5",
    "@types/react": "^19.3.3",
    "@types/react-dom": "^19.3.0",
    "@vitejs/plugin-react": "^5.2.0",
    "tailwindcss": "^4.3.5",
    "typescript": "^6.0.3",
    "vite": "^8.4.5"
  }
}
```

#### `vite.config.ts`
```ts
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [tailwindcss(), react()],
  server: { port: 1420, strictPort: true },
});
```

#### `src/index.css`（CSS `@layer` 順序不可更動）
```css
/* 必要順序：reset → theme → base → astryx-base → astryx-theme → components → utilities */
@layer reset, theme, base, astryx-base, astryx-theme, components, utilities;

@import "@astryxdesign/theme-neutral/fonts.css";
@import "tailwindcss/theme.css" layer(theme);
@import "tailwindcss/preflight.css" layer(base);
@import "@astryxdesign/core/reset.css";
@import "@astryxdesign/core/astryx.css";
@import "@astryxdesign/theme-neutral/theme.css";
@import "@astryxdesign/core/tailwind-theme.css";
@import "tailwindcss/utilities.css" layer(utilities);
```

> **Tailwind Token Bridge**：引入 `@astryxdesign/core/tailwind-theme.css` 後，Tailwind 可直接寫 `bg-body`、`bg-surface`、`bg-card`、`text-primary`、`text-secondary`、`border-border`、`rounded-lg`、`shadow-sm`、`bg-red-subtle`、`text-red-vivid`（台股獲利紅）、`bg-green-subtle`、`text-green-vivid`（台股虧損綠）。
> **繁體中文字體補充**：`theme-neutral/fonts.css` 內建拉丁字體 Figtree，繁體中文將自然回落至系統字體；建議透過主題覆寫或 `body` 設定 `"Figtree", "Microsoft JhengHei UI", "Noto Sans TC", sans-serif` 與等寬數字 `font-variant-numeric: tabular-nums`。

#### `src/main.tsx` 最小範例
```tsx
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { Theme } from '@astryxdesign/core/theme';
import { neutralTheme } from '@astryxdesign/theme-neutral/built';
import './index.css';
import App from './App';

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <Theme theme={neutralTheme} mode="system">
      <App />
    </Theme>
  </StrictMode>,
);
```

### 3.4 Astryx 開發工作流（給後續開發 Agent）
依照 Astryx Skill 規範，建立任何頁面都應先查 CLI 再寫 JSX（避免猜測 props）：
```powershell
astryx build "financial portfolio dashboard with kpi cards and data tables"
astryx template --list
astryx template dashboard-scorecard src/pages/OverviewPage.tsx
astryx component DataTable   # 或 Button / Card / Tabs / Badge / Drawer / TextInput
astryx docs tokens
pnpm exec astryx doctor --built .
```
**常見 API 慣例**：
- `Button`、`Badge`、`Tabs` 文字傳在 `label` prop（`Text`、`Heading`、`Link` 才用 `children`）。
- 布林值皆以 `is` / `has` 開頭（如 `isOpen`、`isDisabled`）。
- 表單輸入統一使用 `value` 與 `onChange`（直接回傳值而非 DOM Event，視元件文件為準）。

### 3.5 金融圖表整合建議
因 `@astryxdesign/charts` 仍在 canary 階段，建議在 Astryx `Card` 容器內搭配兩個成熟圖表庫並讀取 Astryx CSS tokens（`getComputedStyle` 讀取 `--color-text-secondary`、`--color-border` 等）支援淺色／深色自動切換：
- **TradingView `lightweight-charts`**：Tab 5（K 線圖 + 成交量 + VWAP，支援台股紅漲綠跌蠟燭色、1m/5m/15m/60m/1D 切換與盤中即時 1m KBar 追加）。
- **Apache `echarts`**：Tab 1（月度損益柱狀＋累計損益折線雙軸圖）、Tab 6（32 產業類股結構 Treemap／點數貢獻長條圖）。

---

## 4. Dioxus Native (`Dioxus/`) 評估與本機實測結果

### 4.1 本機編譯實測（已驗證成功 ✅）
於本機獨立沙盒建立最小專案（**未使用 WebView**，純 `dioxus-native` + Blitz + WGPU/Vello），在預設 PowerShell 5.1 中不調整任何環境變數直接執行 `cargo build`：

```toml
[package]
name = "dioxus_native_probe"
version = "0.1.0"
edition = "2021"

[dependencies]
dioxus = { version = "0.7.10", features = ["native"] }
```

- **編譯結果**：✅ **Exit code `0`**（0 errors, 0 warnings）
- **首次冷編譯時間**：**5m 36s (337.7s)**（解析並編譯 701 個 crate；增量重建僅需數秒）
- **輸出檔案**：`dioxus_native_probe.exe`（Debug 未壓縮 `52.51 MB`，Release + strip 約 `12–18 MB`）
- **建置依賴**：只需本機已有的 `rustc 1.100.0` + VS 2022 BuildTools MSVC（自動偵測），**完全不需要 CMake、Ninja 或 WebView2**。

### 4.2 實際鎖定的核心 Crate 版本（Dioxus 0.7.10 穩定線）

| 層級 | Crate & 實測版本 | 職責 |
|---|---|---|
| 框架層 | `dioxus 0.7.10` (`features = ["native"]`), `dioxus-native 0.7.10`, `dioxus-native-dom 0.7.10` | RSX、Signals、Hooks、VirtualDOM 驅動 |
| DOM / 樣式 | `blitz-dom 0.2.4`, `stylo 0.8.0`, `taffy 0.9.2`, `blitz-html 0.2.0` | Servo CSS 串接引擎 + Flexbox/Grid 排版引擎 |
| 文字 / 字型 | `parley 0.6.0`, `fontique 0.6.0`, `harfrust 0.3.2`, `skrifa 0.50.0` | 純 Rust 系統字型探索與 CJK 排版塑形（由預設 `system-fonts` 啟用） |
| 繪圖 / 視窗 | `vello 0.6.0`, `anyrender_vello 0.6.2`, `wgpu 26.0.1`, `winit 0.30.13` | GPU Compute Shader 2D 向量繪圖（DX12/Vulkan）與原生視窗 |
| 輔助 / 資源 | `accesskit_windows 0.24.1`, `usvg 0.45.1`, `anyrender_svg 0.6.3`, `blitz-net 0.2.1` | Windows 無障礙、內聯 SVG 繪製、原生網路請求 |

> **版本選擇建議**：crates.io 上雖已有 `0.8.0-alpha.4`（改用 `vello-gpu` feature 與平行 style threading），但仍為 alpha；**強烈建議 `Dioxus/` 鎖定穩定版 `0.7.10`**。若開發期需要 RSX 熱重載，可選擇性安裝 `cargo install dioxus-cli@0.7.12`（執行 `dx serve --platform native`），或直接 `cargo run`。

### 4.3 Dioxus Native (Blitz) CSS / 元件支援與開發限制

| 能力項目 | 支援程度 | Dahow 實作策略 |
|---|---|---|
| Flexbox / CSS Grid / CSS 變數 / 圓角 / 邊框 | ✅ 良好（Taffy + Stylo） | 可用內嵌 `<style>` 撰寫與 Astryx 色彩對齊的乾淨 Design Token CSS，完全避免複雜偽元素 |
| 繁體中文（微軟正黑體 / Noto Sans TC） | ✅ 支援（`system-fonts` + `parley`） | 指定 `font-family: "Microsoft JhengHei UI", "Segoe UI", sans-serif`，數值欄指定 `"Consolas", monospace` |
| 原生 HTTP / SSE / JSON | ✅ 完整 Rust 生態 | 使用 `reqwest 0.12` + `eventsource-stream` + `serde` 直連共用本機後端（內建 `tokio` 多執行緒 runtime） |
| **圖表（K 線 / 柱狀圖 / 折線圖 / 熱圖）** | ⚠️ 無 JavaScript / Canvas JS 庫 | **推薦方案**：以純 Rust 產生**內嵌 `<svg>`**（Blitz 原生啟用 `svg` + `usvg` + `anyrender_svg`，支援高解析度向量繪製 K 線、月度損益圖與產業熱圖）；進階高頻走勢亦可使用 `dioxus-native::CustomPaintSource` 直繪 WGPU/Vello |
| 複雜表單（`<select>`、日期選擇器、虛擬捲動） | ⚠️ 偏基礎 | 以純 RSX 自製分頁器、下拉選單彈層、日期快速按鈕 + `<input type="text">`，避免依賴瀏覽器原生 `<input type="date">` 或複雜 `::before/::after` 與 CSS `transform` 命中測試 |
| 瀏覽器 API（`localStorage`、JS 套件） | ❌ 無 JS 引擎 | 偏好設定與自選股統一存於後端 SQLite，或本地 JSON 檔 |

---

## 5. Tauri (`tauri/`) 架構與建置方案

### 5.1 技術棧與版本選擇
本機已預裝 **Microsoft Edge WebView2 Runtime `159.0.4402.72`**，搭配 **Tauri v2 穩定版**為最輕量、建置最快的方案（**不採用** `tauri 3.0.0-alpha.7`）：

- **Rust 端**：`tauri = "2.13.1"`、`tauri-build = "2.13.1"`、`tauri-plugin-dialog`（CSV 匯出存檔對話框）、`tauri-plugin-opener`（外部開啟連結）。
- **前端**：直接使用共用 `web-ui/`（React 19.3.1 + Astryx 0.7.31 + Tailwind v4 + Vite 8.4.5），搭配 `@tauri-apps/cli@2.13.1`、`@tauri-apps/api@2.13.0`。

### 5.2 Tauri 殼層職責（精簡設計）
Tauri Rust 端 (`tauri/src-tauri/src/lib.rs`) 不重複實作 Shioaji 或 DuckDB，僅負責：
1. **後端行程生命週期管理**：啟動時自動尋找或啟動本機 Python 後端（`uv run --project ../backend --env-file ../flet/.env ... --port <ephemeral> --token <random>`），監聽退出並於視窗關閉（`RunEvent::Exit`）時送出優雅關閉信號觸發 `api.logout()`。
2. **連線資訊注入**：透過 Tauri command `get_backend_config() -> { baseUrl, token }` 提供給 React 前端（避免硬編碼埠號與 token）。
3. **原生桌面體驗**：原生檔案儲存對話框（匯出持股 / 已實現 / SQL 查詢結果為 CSV/JSON）、視窗大小記憶、深淺色標題列同步。

### 5.3 `tauri.conf.json` 關鍵設定
```json
{
  "productName": "Dahow",
  "version": "0.1.0",
  "identifier": "com.dahow.desktop",
  "build": {
    "beforeDevCommand": "pnpm --dir ../web-ui dev",
    "devUrl": "http://localhost:1420",
    "beforeBuildCommand": "pnpm --dir ../web-ui build",
    "frontendDist": "../web-ui/dist"
  },
  "app": {
    "windows": [
      { "title": "Dahow 永豐金證券分析 (Tauri)", "width": 1380, "height": 880, "minWidth": 1024, "minHeight": 700 }
    ]
  }
}
```

---

## 6. CEF (`cef/`) Windows 執行時期評估與實作方案

### 6.1 三大 CEF 方案比較

| 方案 | 套件 / 版本 | 穩定度 | 本機工具需求 | 首次下載 / 建置成本 | 評價 |
|---|---|---|---|---|---|
| **① 獨立 Rust `cef` (`tauri-apps/cef-rs`)** | `cef = "158.1.1+158.0.7"` | ✅ **穩定（Chromium 158）** | Rust + VS BuildTools MSVC + **VS CMake 3.31 + Ninja 1.12**（皆已安裝） | 首次自動下載 ~1GB CEF binary（可用 `CEF_PATH` 快取共用），首次編譯 `libcef_dll_wrapper` 約 2–4 分鐘 | 🏆 **最推薦**：Rust 語意安全、與 `tauri/`/`Dioxus/` 統一工具鏈、零 Tauri v3 alpha 風險、完整 Chromium 158 與 DevTools |
| **② `tauri-runtime-cef`** | `3.0.0-alpha.8` + `tauri 3.0.0-alpha.7` | ⚠️ **Alpha（破壞性變更風險）** | 同上（底層仍依賴 `cef-dll-sys` + CMake + Ninja） | 同上 ~1GB CEF + 額外 Tauri 3 alpha API 遷移成本 | ❌ 暫不建議：`tauri/` 已使用穩定的 Tauri v2，混用 v3 alpha 會增加維護成本與不確定性 |
| **③ 純 C++ CEF (`cefsimple`)** | 官方 C++ Binary Distribution | ✅ 穩定 | MSVC + CMake + Ninja | 同上 ~1GB + 大量 C++ 樣板（子行程管理、HTTP/靜態檔、UTF-8/Win32 封裝） | ❌ 性價比低：完全重複造輪子且脫離本工作區 Rust 生態 |

### 6.2 推薦方案實作細節：獨立 Rust `cef` (`cef-rs 158.1.1+158.0.7`)

#### Step 1：PowerShell 建置環境設定（使用本機既有 VS 2022 BuildTools）
`cef-dll-sys` 的 `build.rs` 透過 `cmake::Config::new().generator("Ninja")` 編譯 `libcef_dll_wrapper`。在 PowerShell 5.1 建置 `cef/` 前執行：

```powershell
# 將 VS 2022 BuildTools 內附的 CMake 3.31 與 Ninja 1.12 加入本次會話 PATH
$vsCmake = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake"
$env:PATH = "$vsCmake\CMake\bin;$vsCmake\Ninja;$env:PATH"

# 建議設定共用 CEF 快取目錄，避免每次 cargo clean 重抓 ~1GB CEF 二進位檔
$env:CEF_PATH = "$env:USERPROFILE\.local\share\cef"
```

#### Step 2：Windows 單一執行檔開發模式 vs 沙盒發布模式
研究 `tauri-apps/cef-rs` 的 `examples/cefsimple/src/main.rs` 發現一項關鍵 Windows 行為：
- 預設啟用 `sandbox` feature 時，Windows 不能直接執行 `.exe`，必須編譯成 `cdylib` 並搭配 `bootstrap.exe` 與 `bundle-cef-app` 打包。
- **開發期強烈建議停用 `sandbox`**（`cef = { version = "158.1.1+158.0.7", default-features = false }`，並於 `Settings { no_sandbox: 1, ..Default::default() }` 初始化）：可直接 `cargo run` 產生單一 `dahow-cef.exe`（`cef-dll-sys` 會自動將 `libcef.dll`、`.pak`、`icudtl.dat` 複製到 `target/debug/` 旁），大幅簡化開發與除錯！發布時再按需開啟 `sandbox` 並以 `bundle-cef-app` 打包。

#### Step 3：載入共用 React 19 + Astryx 前端與後端整合
`cef/` 啟動流程極度簡潔：
1. 檢查 CEF 子行程（`execute_process(...)`；若為 renderer/gpu/utility 子行程立即 return，**絕不**重複啟動 Python 後端！）。
2. 僅在 **Browser 主行程**啟動共用 Python 後端（`127.0.0.1:<port>`，同時提供 `/api/*`、`/events/*` 與靜態掛載 `web-ui/dist`——開發模式則改連 Vite `http://localhost:1420`）。
3. CEF 視窗導向 `http://127.0.0.1:<port>/?token=<session_token>`（或透過自訂請求標頭注入 token）。
4. 關閉主視窗並離開 `run_message_loop()` 後，依序呼叫 `cef::shutdown()` 與終止 Python 後端行程（觸發 `api.logout()`）。

### 6.3 `web-ui/` 跨 Tauri / CEF 的薄型平台橋接 (`PlatformAdapter`)
為確保 `tauri/` 與 `cef/` 100% 共享 React 19 + Astryx 頁面，僅需一層 ~40 行的 `src/lib/platform.ts`：
- **後端組態取得**：若偵測到 `window.__TAURI_INTERNALS__`，呼叫 `invoke('get_backend_config')`；否則（CEF 或純瀏覽器開發模式）從 URL query / `window.__DAHOW_CONFIG__` 或同源 `window.location.origin` 取得 `baseUrl` 與 `token`。
- **CSV / JSON 檔案匯出**：Tauri 模式可呼叫 `@tauri-apps/plugin-dialog` 存檔；CEF 模式直接使用標準 `<a download>` Blob 下載（CEF `DownloadHandler` 處理）或後端匯出端點。

---

## 7. 共用本機後端架構設計（Shared Local Backend）

### 7.1 為何採用「共用 Python HTTP+JSON+SSE 後端」而非在 Rust 重寫？

| 考量面向 | 方案 A：共用 Python 本機後端 (`backend/`) | 方案 B：Rust 直連 SQLite/DuckDB + Python Shioaji 橋接 |
|---|---|---|
| **Shioaji 1.8.1 相容性** | ✅ 原生呼叫官方 Python SDK，支援全部帳務／行情／零流量串流回呼 | ⚠️ 仍需跑一個 Python 子行程封裝 Shioaji，無法擺脫 Python |
| **連線與配額治理** | ✅ 單一行程集中控管 **1 條登入連線**、**200 訂閱上限**、**25 req/5s 帳務節流**、**500MB 配額追蹤** | ⚠️ 多行程各自讀寫容易觸發連線數超標（最多 5 條）或 SQLite 寫入鎖衝突 |
| **DuckDB 2.0+ 分析一致性** | ✅ 單一 `AnalyticsEngine`（`ATTACH ... (TYPE sqlite, READ_ONLY)`），4 個 TEMP Views 與 10 組無勝率 SQL Presets 四端完全一致 | ❌ Rust `duckdb` crate 需編譯巨型 C++ 原始碼（極慢）且需重複維護雙份 SQL 與 View 定義 |
| **四端開發效率** | ✅ `flet` 可直接 import 核心模組（或同連 HTTP），`tauri`/`cef`/`Dioxus` 全部走標準 REST + SSE | ❌ 需維護兩套資料層與序列化工藝 |

**結論：強烈採用方案 A（共用 Python 3.14 本機後端服務 `backend/`）**。

### 7.2 系統總覽架構圖

```mermaid
flowchart TB
    subgraph UIs["四大統一桌面前端 (8 頁籤 / 紅賺綠賠 / 無勝率)"]
        Flet["flet/ (Flet 1.1.4 Python)"]
        Tauri["tauri/ (Tauri v2 + WebView2)"]
        CEF["cef/ (cef-rs 158 Chromium)"]
        Dioxus["Dioxus/ (Dioxus Native 0.7.10 Blitz+WGPU)"]
    end

    subgraph SharedWeb["共用 React 前端"]
        WebUI["web-ui/ (React 19 + Astryx 0.7.31 + Tailwind v4 + Vite 8)"]
    end

    Tauri --> WebUI
    CEF --> WebUI

    subgraph Backend["共用本機後端 backend/ (Python 3.14 + FastAPI/Starlette + Uvicorn)"]
        API["REST JSON API + SSE Event Bus (127.0.0.1:port + X-Dahow-Token)"]
        Guard["ReadOnlyShioajiService (單連線 / 節流 0.25s / 200 訂閱配額 / 嚴格封鎖下單)"]
        Store["SQLite Storage (WAL 模式, 單寫入者)"]
        Duck["DuckDB 2.0.1 AnalyticsEngine (READ_ONLY SQLite Attach, 無勝率)"]
    end

    Flet -.->|"直呼核心模組或 HTTP/SSE"| Backend
    WebUI -->|"HTTP + SSE"| API
    Dioxus -->|"reqwest + eventsource-stream"| API

    API --> Guard
    API --> Store
    API --> Duck
    Guard -->|"寫入快取"| Store
    Guard -->|"零流量即時推播"| API
    Guard -->|"唯讀 API (flet/.env)"| SJ[("永豐金 Shioaji 1.8.1")]
    Store --> DB[("dahow.db (SQLite)")]
    Duck -.->|"READ_ONLY"| DB
```

### 7.3 技術實作與安全治理設計
- **套件依賴**（於 `backend/pyproject.toml`，沿用 `uv` + Python 3.14 + `ruff`/`ty` strict）：
  - `shioaji>=1.8.1`、`duckdb>=2.0.1`、`fastapi>=0.115`（或 `starlette`）、`uvicorn[standard]`、`sse-starlette`、`pydantic>=2`。
- **SQLite 併發與資料路徑**：
  - 預設路徑透過環境變數 `DAHOW_DB_PATH` 指定（預設指向 `C:\Users\sean2\Desktop\vb\Dahow\flet\data\dahow.db`，讓 Flet 與其他三大框架立即共享同一份已同步資料！）。
  - 開啟 `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=30000;`；唯獨 `backend/`（或單一同步鎖）寫入，DuckDB 永遠以 `READ_ONLY` 掛載。
- **本機安全邊界**：
  - 僅綁定 `127.0.0.1`（絕不綁定 `0.0.0.0`）。
  - 每次啟動產生隨機 32-byte `X-Dahow-Token`（開發模式可選擇 `--dev-no-auth` 或固定本機 token），所有 `/api/*` 與 `/events/*` 皆驗證 token 與嚴格 localhost CORS。
  - **靜態託管**：啟動參數 `--static-dir ../web-ui/dist` 可同時作為 `cef/` 的離線前端檔案伺服器。
- **唯讀硬性防護（Defense in Depth）**：
  - `ReadOnlyShioajiService` 絕不封裝亦不暴露 `place_order`、`update_order`、`cancel_order`、`activate_ca`、`list_trades` 修改操作；登入強制寫死 `subscribe_trade=False`；行程結束於 `lifespan` shutdown 必呼 `api.logout()`。
  - DuckDB 自訂查詢端點沿用唯讀白名單/黑名單防護，並於 `READ_ONLY` attach 連線中執行，徹底杜絕 DML/DDL 注入。
- **串流與連線生命週期**：
  - 採「按需連線 + 閒置休眠」或「單一常駐唯讀連線（當使用者開啟即時看盤或大盤訊號牆時）」，自動追蹤已訂閱清單並限制總數 `<= 200`，前端斷線且無訂閱者時自動 `unsubscribe` 釋放額度。

---

## 8. 統一 REST + SSE API 契約（對應 8 大功能頁籤）

所有回應統一使用 JSON（UTF-8），錯誤統一回傳 `{ "error": { "code": "...", "message": "..." } }`。**所有 API 回應欄位皆不含 `win_rate`（勝率）**。

### 8.1 系統狀態、配額與增量同步（全域頂部狀態列）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/health` | 健康檢查與版本資訊 | `{ status, duckdb_version, shioaji_version, db_path, read_only: true, signed, connected, active_subscriptions }` |
| `GET /api/meta` | 快取統計、最新餘額、流量配額、市場時段 | `cache_stats` + `{ usage_mb, usage_limit_mb, connections, market_session: { tw, us } }` |
| `POST /api/sync/jobs` | 啟動增量同步背景工作 | Body: `{ begin_date, end_date, fetch_details, force, scopes: ["realized","positions","regulatory","index","daily_quotes"] }` → `{ job_id }` |
| `DELETE /api/sync/jobs/{job_id}` | 中止進行中的同步（觸發 `cancel_event`） | `{ cancelled: true }` |
| `GET /api/sync/jobs/{job_id}/events` | **SSE** 同步進度串流 | `event: progress` `{ message, fraction }`、`event: done` `SyncReport`、`event: error` |
| `POST /api/cache/clear` | 清除本地快取（需顯式 `confirm: true`） | `{ cleared: true }` |

### 8.2 Tab 1 總覽（Overview）與帳務快照

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/overview/kpis` | 總覽 KPI（**無勝率**） | Query: `start_date`, `end_date`, `keyword`, `pnl_filter` (`all`/`win`/`loss`) → 回傳 `trade_count`, `symbol_count`, `total_pnl`, `total_cost`, `total_return_pct`, `gross_profit`, `gross_loss`, `profit_factor`, `avg_win`, `avg_loss`, `total_fee`, `total_tax`, `avg_holding_days`, `pos_*`, `acc_balance` |
| `GET /api/overview/monthly` | 月度已實現損益與累計走勢 | Query 同上 → `[{ month, trades, shares, buy_cost, sell_amount, pnl, return_pct, cum_pnl, fees_and_tax }]` |
| `GET /api/overview/symbols` | 各標的已實現損益排行 | Query 同上 → `[{ code, name, trades, shares, buy_cost, sell_amount, pnl, return_pct, avg_holding_days, fees_and_tax }]` |
| `GET /api/overview/net-worth` | 歷史資產淨值走勢 (`account_snapshots`) | `[{ snapshot_date, acc_balance, total_cost, total_market_value, total_unrealized_pnl, total_ex_dividends }]` |
| `GET /api/account/settlements` | T / T+1 / T+2 交割款 | `[{ t_day, date, amount }]` |
| `GET /api/account/trading-limits` | 電子／資券交易額度（08:30–15:00 有效，盤外回傳最新快取與 `stale: true`） | `{ trading_limit, trading_used, trading_available, margin_*, short_*, updated_at, stale }` |

### 8.3 Tab 2 目前持股（Positions）與 Tab 3 已實現損益（Realized）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/positions` | 精確股數持股＋逐筆買入明細＋風險旗標 | Query: `keyword` → `{ positions: [{ ...p, is_punish, is_notice, lots: [...] }], settlements }` |
| `GET /api/positions/dca-vs-lot` | 零股／定期定額 vs 整張成本分析 | DuckDB 彙總結果 |
| `GET /api/realized` | 已實現損益列表（支援篩選、排序、分頁） | Query: `start_date`, `end_date`, `keyword`, `pnl_filter`, `sort_by`, `page`, `page_size` → `{ total, items }` |
| `GET /api/realized/{pl_id}/details` | 單筆已實現損益之買入配對明細 | `[{ buy_date, code, quantity, buy_price, cost, fee, tax, ex_dividend_amt, interest, dseq, trade_type, cond }]` |
| `GET /api/realized/summary` | 官方 `list_profit_loss_summary` 彙總對帳 | Query: `start_date`, `end_date` → `{ total, by_symbol }` |

### 8.4 Tab 4 自選與即時看盤（Watchlist & Live）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/watchlists` | 取得全部本地自選群組與標的（SQLite） | `[{ id, name, items: [{ region, security_type, code, name, snapshot }] }]` |
| `POST /api/watchlists` / `DELETE /api/watchlists/{id}` | 新增／刪除自選群組 | Body: `{ name }` |
| `POST /api/watchlists/{id}/items` / `DELETE /api/watchlists/{id}/items/{code}` | 新增／移除自選標的（支援 TW/US/IDX） | Body: `{ region, security_type, code }` |
| `POST /api/market/snapshots/refresh` | 單鍵更新指定標的或自選群組快照（不輪詢） | Body: `{ items: [{ region, security_type, code }] }` → 寫入 `market_snapshots` 並回傳 |

### 8.5 Tab 5 K 線與個股健檢（Charts & Inspector）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/contracts/search` | 搜尋全市場商品（台股／美股／指數） | Query: `q`, `region`, `limit` → 查本地 `contract_catalog` |
| `GET /api/contracts/{region}/{code}/info` | 個股完整規格（漲跌停、當沖、資券、RBICS、ETF 成分/費用） | 合併 `contract_catalog` + `contracts.info` + `credit_enquires` + `short_stock_sources` |
| `GET /api/market/kbars` | K 線資料（自動先查 SQLite，缺段才呼叫 Shioaji，再由 DuckDB `time_bucket` 重採樣） | Query: `region`, `code`, `start`, `end`, `interval` (`1m`/`5m`/`15m`/`60m`/`1d`) → `[{ ts, open, high, low, close, volume, amount, vwap }]` |
| `GET /api/market/ticks` | 單日逐筆 Ticks（盤中控管計數防觸發 10 次上限） | Query: `region`, `code`, `date` |

### 8.6 Tab 6 大盤結構與市場雷達（Market Radar）與 Tab 7 風控監理（Risk & Credit）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/market/index-components/{index_code}` | `IX0001` / `IX0043` 32 產業類股結構與權值貢獻排行 | Query: `refresh=false` → `{ industries: [...], top_contributors: [...], components: [...] }` |
| `GET /api/market/scanners` | 6 種排行榜 (`ChangePercentRank`, `VolumeRank`, `AmountRank`, ...) | Query: `scanner_type`, `date`, `count`, `ascending`, `refresh` |
| `GET /api/market/daily-quotes` | 全市場 2,000+ 檔盤後日行情與條件篩選 | Query: `date`, `min_amount`, `min_amplitude`, `sort_by`, `limit` |
| `GET /api/risk/radar` | 持股＋自選股監理與籌碼風險雷達 (`v_portfolio_risk_radar`) | `[{ code, name, sources, punish, notice, margin_unit, short_unit, short_stock_source }]` |
| `GET /api/risk/punish` / `GET /api/risk/notice` | 全市場處置股／注意股（含 `is_held`/`is_watched` 標記） | Query: `refresh=false` |
| `POST /api/risk/credit/refresh` | 批次更新指定代碼之資券餘額與或有券源 | Body: `{ codes: [...] }` |

### 8.7 Tab 8 DuckDB SQL 工作台（SQL Studio）與零流量即時串流（SSE）

| Method & Endpoint | 用途 | 關鍵參數 / 回應摘要 |
|---|---|---|
| `GET /api/sql/presets` | 取得 10 組內建無勝率 DuckDB SQL 範本與可用 Tables/Views Schema | `{ presets: [...], tables: [...], views: [...] }` |
| `POST /api/sql/query` | 執行唯讀 DuckDB SQL 查詢（限流 `limit<=2000`） | Body: `{ sql, limit }` → `{ columns, rows, row_count, elapsed_ms }` |
| `POST /api/stream/subscriptions` | 設定本會話欲訂閱之零流量即時標的（嚴控總數 `<=200`） | Body: `{ ticks: [...], bidasks: [...], odd_lots: [...], kbars: [...], index_streams: bool, scanner_signals: [...] }` |
| `GET /api/stream/events` | **SSE** 統一零流量即時行情推播通道 | Event types: `tick`, `bidask`, `odd_tick`, `kbar_1m`, `us_tick`, `us_halt`, `calc_index`, `industry_contrib`, `scanner_signal` |

---

## 9. 建議實作路線圖與驗證清單

1. **階段 1 — 共用資料與後端核心 (`backend/`)**
   - 依 `docs/shioaji_readonly_spec.md` 第 6–7 節擴充 SQLite Schema（12 張新表）與 DuckDB 2.0+ `AnalyticsEngine`（4 Views + 10 無勝率 Presets）。
   - 建立 `backend/`（`uv` + Python 3.14 + `FastAPI` + `uvicorn` + `sse-starlette` + 嚴格 `ruff`/`ty`），實作第 8 節全部唯讀 REST + SSE 端點與自動化離線整合測試。
   - 同時 `flet/` Phase 2 對齊相同的 8 頁籤與新資料表（可直接使用相同核心模組或連至後端）。
2. **階段 2 — 共用 React 19 + Astryx 前端 (`web-ui/`)**
   - 使用第 3 節驗證過的 Vite 8 + React 19 + `@astryxdesign/core@0.7.31` + `@astryxdesign/theme-neutral@0.7.31` + Tailwind v4 + `lightweight-charts` + `echarts` 建立 `web-ui/`。
   - 先執行 `pnpm exec astryx init` 與 `astryx build` / `astryx template`，實作 8 大統一頁籤與 `PlatformAdapter`，並以 `pnpm exec astryx doctor --built .` 確保 0 failures。
3. **階段 3 — Tauri v2 殼層 (`tauri/`)**
   - 建立 `tauri/`（`tauri 2.13.1`），掛載 `../web-ui/dist`，串接 Python 後端自動啟動／關閉與 `get_backend_config`，驗證 Windows 視窗開啟與全 8 頁籤互動。
4. **階段 4 — CEF 殼層 (`cef/`)**
   - 設定 `$env:CEF_PATH` 與 VS CMake/Ninja PATH，以 `cef = { version = "158.1.1+158.0.7", default-features = false }` 建立單一執行檔 Chromium 158 殼層，掛載 `backend/` 靜態託管的 `web-ui/dist`，驗證開關機生命週期無殘留行程。
5. **階段 5 — Dioxus Native 原生應用 (`Dioxus/`)**
   - 在已建立的 `Dioxus/` 目錄中以 `dioxus = { version = "0.7.10", features = ["native"] }` + `reqwest` + `eventsource-stream` 實作純 Rust GPU 渲染的 8 大頁籤（含純 Rust SVG K 線與損益圖表），對齊相同後端 API 與紅賺綠賠／無勝率規範。
