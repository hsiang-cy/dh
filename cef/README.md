# Dahow CEF 桌面殼層 (`cef/`)

獨立 **Rust CEF (`cef-rs 158.1.1+158.0.7`)** Windows Chromium 158 桌面外殼，負責：

- 正確處理 CEF 多行程啟動（`cef::execute_process` 讓 renderer / GPU / utility 子行程立即返回，**絕不**重複啟動 Python 後端）。
- 僅於 Browser 主行程自動啟動共用 Python 後端（`uv run --project ../backend [--env-file ../flet/.env] python -m dahow_backend --host 127.0.0.1 --port 0 --db-path ../flet/data/dahow.db --static-dir ../web-ui/dist`，帶 `CREATE_NO_WINDOW`），或於指定 `DAHOW_BACKEND_URL` 時直接連線。
- 解析後端啟動輸出的 JSON 行 `{"port": ..., "token": "..."}`，開啟 `1440×900` 原生 Windows CEF Chromium 視窗（標題：`Dahow — 永豐金交易與行情分析 (CEF)`）並載入 `http://127.0.0.1:<port>/?token=<token>`。
- 內建快捷鍵與桌面整合：
  - `F12` 或 `Ctrl+Shift+I`：開啟／關閉 Chromium DevTools 視窗。
  - `F5` / `Ctrl+F5`：重新整理／忽略快取重新整理。
  - 檔案下載（`DownloadHandler`）：開啟原生 Windows「另存新檔」對話框，支援前端 CSV/JSON 匯出。
- 透過 **Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)** 與 Rust `Drop` 守衛，於視窗關閉、CEF 結束或異常中止時可靠終止 `uv` 與子行程 `python`，避免殘留孤兒行程。

## 目錄結構

```text
cef/
├── Cargo.toml
├── build.ps1                       # 自動設定 VS CMake/Ninja PATH、CEF_PATH、編譯並同步執行期檔案
├── run.ps1                         # 建置（可選 -NoBuild）並啟動 dahow-cef.exe
├── resources/
│   └── dahow-cef.exe.manifest      # Windows 10/11 相容性與 PerMonitorV2 高 DPI 清單
└── src/
    ├── main.rs                     # CEF 多行程進入點、Settings、訊息迴圈與收尾
    ├── app.rs                      # App / Client / Views WindowDelegate / DevTools / DownloadHandler
    ├── backend.rs                  # Python 後端啟動、JSON 解析與 Windows Job Object 生命週期管理
    └── config.rs                   # 環境變數與工作區路徑解析
```

## 環境需求與快取設計

- **Rust**：`stable-x86_64-pc-windows-msvc`
- **Visual Studio 2022 BuildTools**：MSVC 工具組與內附的 CMake (`3.31+`) 及 Ninja (`1.12+`) — `build.ps1` 會自動將兩者加入該次 PowerShell 會話的 `PATH`，無需手動設定。
- **共用 CEF 二進位快取 (`$env:CEF_PATH`)**：預設使用 `%USERPROFILE%\.cache\cef`（例如 `C:\Users\sean2\.cache\cef`）。首次編譯時 `cef-dll-sys` 會自動下載並解壓 CEF 158 至該目錄，後續重建或跨工作區建置皆直接複用，不會重複下載 ~1GB 檔案。

> 本專案採用單一執行檔開發模式（`cef = { version = "158.1.1", default-features = false }` 搭配 `Settings { no_sandbox: 1, .. }`），可直接執行 `target/debug/dahow-cef.exe`。

## 建置與執行（Windows PowerShell 5.1）

```powershell
# 1. 編譯 Debug 版本（首次會下載 CEF 至 $env:CEF_PATH 並編譯 libcef_dll_wrapper）
.\cef\build.ps1

# 執行 Clippy 與單元測試並編譯
.\cef\build.ps1 -Clippy -Test

# 編譯 Release 版本
.\cef\build.ps1 -Release

# 2. 啟動桌面應用（自動啟動共用 Python 後端並載入 web-ui/dist）
.\cef\run.ps1

# 跳過重編直接啟動，或改連至開發中的 Vite / 已啟動後端
.\cef\run.ps1 -NoBuild
.\cef\run.ps1 -NoBuild -BackendUrl "http://127.0.0.1:1420" -BackendToken "dev-token"
```

## 支援環境變數

| 變數 | 說明 | 預設值 |
|---|---|---|
| `CEF_PATH` | CEF 二進位檔共用快取目錄 | `%USERPROFILE%\.cache\cef` |
| `DAHOW_BACKEND_URL` | 若設定則直接連線，不自動啟動 Python 子行程 | （空，自動啟動） |
| `DAHOW_BACKEND_TOKEN` | 搭配 `DAHOW_BACKEND_URL` 使用的存取權杖 | （空） |
| `DAHOW_BACKEND_DIR` | 共用 Python 後端目錄 | `../backend` |
| `DAHOW_ENV_FILE` | Shioaji 憑證 `.env` 路徑（檔案不存在時自動省略 `--env-file`） | `../flet/.env` |
| `DAHOW_DB_PATH` | 共用 SQLite 資料庫路徑 | `../flet/data/dahow.db` |
| `DAHOW_STATIC_DIR` | 前端建置靜態檔目錄 | `../web-ui/dist` |
| `DAHOW_CEF_CACHE_DIR` | Chromium 瀏覽器快取與 Cookie 目錄 | `%LOCALAPPDATA%\Dahow\cef-cache` |
| `DAHOW_REMOTE_DEBUGGING_PORT` | 啟用 Chromium Remote Debugging 埠號（1024–65535） | `0`（停用） |
| `DAHOW_BACKEND_TIMEOUT_SECS` | 等待後端啟動 JSON 的逾時秒數 | `45` |
