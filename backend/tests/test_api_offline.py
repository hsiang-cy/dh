"""離線自動化整合測試：以既有 dahow.db 副本驗證全站唯讀 REST / SQL / CSV / SPA / CLI 功能。"""

from __future__ import annotations

import datetime as dt
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import httpx
import pytest
from fastapi.testclient import TestClient

from dahow_backend.app import create_app
from dahow_backend.config import TAIPEI_TZ, BackendConfig, is_tw_trading_limits_window
from dahow_backend.storage import Storage

if TYPE_CHECKING:
    from collections.abc import Generator

MAIN_REPO_DB = Path(r"C:\Users\sean2\Desktop\vb\Dahow\flet\data\dahow.db")
TEST_TOKEN = "test-dahow-local-token-123456"  # noqa: S105
FORBIDDEN_WIN_RATE_TERMS = ("win_rate", "winrate", "勝率")


def _assert_no_win_rate(payload: object) -> None:
    text = json.dumps(payload, ensure_ascii=False).lower()
    for term in FORBIDDEN_WIN_RATE_TERMS:
        assert term not in text, f"偵測到禁止出現的勝率關鍵字：{term}"


@pytest.fixture
def db_copy(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """建立 dahow.db 離線測試副本，並清除 Shioaji 金鑰環境變數確保零 API 呼叫。"""
    monkeypatch.delenv("SJ_API_KEY", raising=False)
    monkeypatch.delenv("SJ_SEC_KEY", raising=False)
    target = tmp_path / "dahow.db"
    if MAIN_REPO_DB.is_file():
        shutil.copy2(MAIN_REPO_DB, target)
    return target


@pytest.fixture
def client(db_copy: Path) -> Generator[TestClient]:
    cfg = BackendConfig(host="127.0.0.1", port=0, db_path=db_copy, token=TEST_TOKEN)
    app = create_app(cfg)
    with TestClient(app) as tc:
        yield tc


def _headers() -> dict[str, str]:
    return {"X-Dahow-Token": TEST_TOKEN}


def test_health_and_token_auth(client: TestClient) -> None:
    # /api/health 可於啟動輪詢時不帶 token 呼叫
    res = client.get("/api/health")
    assert res.status_code == 200
    body = res.json()
    assert body["status"] == "ok"
    assert body["read_only"] is True
    assert body["offline_mode"] is True
    assert body["duckdb_version"].startswith("2.")
    assert body["shioaji_version"] == "1.8.1"

    # 其餘 /api/* 未帶 token 回傳 401
    unauth = client.get("/api/overview/kpis")
    assert unauth.status_code == 401
    assert unauth.json()["error"]["code"] == "UNAUTHORIZED"

    # 帶 ?token= 查詢參數亦允許（供 SSE / 下載）
    by_query = client.get("/api/bootstrap", params={"token": TEST_TOKEN})
    assert by_query.status_code == 200
    assert by_query.json()["read_only"] is True


def test_overview_and_zero_win_rate(client: TestClient) -> None:
    kpis_res = client.get("/api/overview/kpis", headers=_headers())
    assert kpis_res.status_code == 200
    kpis = kpis_res.json()
    _assert_no_win_rate(kpis)
    assert "total_pnl" in kpis
    assert "total_return_pct" in kpis
    assert "avg_holding_days" in kpis
    assert "pos_count" in kpis
    assert "acc_balance" in kpis

    monthly_res = client.get("/api/overview/monthly", headers=_headers())
    assert monthly_res.status_code == 200
    monthly = monthly_res.json()
    _assert_no_win_rate(monthly)

    symbols_res = client.get("/api/overview/symbols", headers=_headers())
    assert symbols_res.status_code == 200
    symbols = symbols_res.json()
    _assert_no_win_rate(symbols)

    nw_res = client.get("/api/overview/net-worth", headers=_headers())
    assert nw_res.status_code == 200
    assert isinstance(nw_res.json(), list)

    meta_res = client.get("/api/meta", headers=_headers())
    assert meta_res.status_code == 200
    meta = meta_res.json()
    assert meta["read_only"] is True
    assert "market_session" in meta
    assert "usage_limit_mb" in meta

    usage_res = client.get("/api/usage", headers=_headers())
    assert usage_res.status_code == 200
    assert usage_res.json()["source"] == "cached"


def test_realized_positions_settlements_and_trading_limits(client: TestClient) -> None:
    realized_res = client.get("/api/realized", params={"page": 1, "page_size": 20}, headers=_headers())
    assert realized_res.status_code == 200
    realized = realized_res.json()
    _assert_no_win_rate(realized)
    assert "total" in realized
    assert "items" in realized
    if realized["items"]:
        pl_id = realized["items"][0]["id"]
        det_res = client.get(f"/api/realized/{pl_id}/details", headers=_headers())
        assert det_res.status_code == 200
        assert isinstance(det_res.json(), list)

    summary_res = client.get("/api/realized/summary", headers=_headers())
    assert summary_res.status_code == 200
    summary = summary_res.json()
    _assert_no_win_rate(summary)
    assert "total" in summary
    assert "by_symbol" in summary

    pos_res = client.get("/api/positions", headers=_headers())
    assert pos_res.status_code == 200
    pos_body = pos_res.json()
    _assert_no_win_rate(pos_body)
    assert "positions" in pos_body
    assert "settlements" in pos_body

    dca_res = client.get("/api/positions/dca-vs-lot", headers=_headers())
    assert dca_res.status_code == 200
    assert isinstance(dca_res.json(), list)

    stl_res = client.get("/api/account/settlements", headers=_headers())
    assert stl_res.status_code == 200
    assert isinstance(stl_res.json(), list)

    bal_res = client.get("/api/account/balance", headers=_headers())
    assert bal_res.status_code == 200
    assert "acc_balance" in bal_res.json()

    # trading_limits 優雅降級測試（盤外與離線都不報錯）
    tl_res = client.get("/api/account/trading-limits", params={"refresh": True}, headers=_headers())
    assert tl_res.status_code == 200
    tl = tl_res.json()
    assert tl["stale"] is True
    assert "trading_limit" in tl

    # 驗證時段判斷函式（週一 10:00 可查、週一 16:00 不可查、週六 10:00 不可查）
    assert is_tw_trading_limits_window(dt.datetime(2026, 12, 21, 10, 0, tzinfo=TAIPEI_TZ)) is True
    assert is_tw_trading_limits_window(dt.datetime(2026, 12, 21, 16, 0, tzinfo=TAIPEI_TZ)) is False
    assert is_tw_trading_limits_window(dt.datetime(2026, 12, 19, 10, 0, tzinfo=TAIPEI_TZ)) is False


def test_watchlists_crud(client: TestClient) -> None:
    initial = client.get("/api/watchlists", headers=_headers())
    assert initial.status_code == 200
    groups = initial.json()
    assert len(groups) >= 1
    assert any(g["name"] == "核心觀察" for g in groups)

    # Create
    created = client.post("/api/watchlists", json={"name": "半導體追蹤"}, headers=_headers())
    assert created.status_code == 201
    wl_id = created.json()["id"]

    # Duplicate name -> 409
    dup = client.post("/api/watchlists", json={"name": "半導體追蹤"}, headers=_headers())
    assert dup.status_code == 409

    # Rename
    renamed = client.patch(f"/api/watchlists/{wl_id}", json={"name": "AI 權值"}, headers=_headers())
    assert renamed.status_code == 200
    assert renamed.json()["name"] == "AI 權值"

    # Add items (TW + US)
    add_tw = client.post(
        f"/api/watchlists/{wl_id}/items",
        json={"region": "TW", "security_type": "STK", "code": "2330", "note": "護國神山"},
        headers=_headers(),
    )
    assert add_tw.status_code == 201
    add_us = client.post(
        f"/api/watchlists/{wl_id}/items",
        json={"region": "US", "security_type": "STK", "code": "NVDA", "note": "AI GPU"},
        headers=_headers(),
    )
    assert add_us.status_code == 201

    after_add = client.get("/api/watchlists", headers=_headers()).json()
    target = next(g for g in after_add if g["id"] == wl_id)
    assert {i["code"] for i in target["items"]} == {"2330", "NVDA"}

    # Remove single item
    rem = client.delete(
        f"/api/watchlists/{wl_id}/items/NVDA",
        params={"region": "US", "security_type": "STK"},
        headers=_headers(),
    )
    assert rem.status_code == 200
    assert rem.json()["deleted"] is True

    # Delete watchlist
    deleted = client.delete(f"/api/watchlists/{wl_id}", headers=_headers())
    assert deleted.status_code == 200
    assert deleted.json()["deleted"] is True


def test_all_10_sql_presets_and_readonly_guard(client: TestClient) -> None:
    presets_res = client.get("/api/sql/presets", headers=_headers())
    assert presets_res.status_code == 200
    body = presets_res.json()
    _assert_no_win_rate(body)

    presets = body["presets"]
    assert len(presets) == 10
    expected_ids = {
        "monthly_pnl",
        "by_symbol",
        "holding_buckets",
        "dca_vs_lot",
        "buy_calendar",
        "portfolio_risk_radar",
        "industry_structure",
        "kbar_15m_vwap",
        "market_top_turnover",
        "net_worth_history",
    }
    assert {p["id"] for p in presets} == expected_ids

    # 逐一執行全部 10 組預設查詢
    for preset in presets:
        q_res = client.post("/api/sql/query", json={"sql": preset["sql"], "limit": 100}, headers=_headers())
        assert q_res.status_code == 200, f"Preset {preset['id']} failed: {q_res.text}"
        q_data = q_res.json()
        _assert_no_win_rate(q_data)
        assert "columns" in q_data
        assert "rows" in q_data
        assert q_data["elapsed_ms"] >= 0

    # 嚴格封鎖寫入／系統／多語句 SQL
    for bad_sql in (
        "DELETE FROM profit_loss",
        "DROP TABLE meta",
        "INSERT INTO meta VALUES ('x', 'y')",
        "UPDATE meta SET value = 'bad'",
        "ATTACH ':memory:' AS x",
        "PRAGMA version",
        "SELECT 1; DROP TABLE meta",
    ):
        bad_res = client.post("/api/sql/query", json={"sql": bad_sql}, headers=_headers())
        assert bad_res.status_code == 400
        assert bad_res.json()["error"]["code"] == "READONLY_SQL_ERROR"


def test_kbars_market_risk_and_csv_export(db_copy: Path, client: TestClient) -> None:
    # 寫入幾筆測試 K 棒驗證 DuckDB time_bucket 重採樣與 VWAP
    storage = Storage(db_copy)
    base_ts = 1_766_307_600_000_000_000  # 2025-12-21 09:00:00 UTC in ns
    storage.upsert_kbars(
        [
            {
                "region": "TW",
                "code": "2330",
                "ts": base_ts + i * 60_000_000_000,
                "open": 1000.0 + i,
                "high": 1005.0 + i,
                "low": 999.0 + i,
                "close": 1002.0 + i,
                "volume": 100 + i * 10,
                "amount": (100 + i * 10) * (1002.0 + i) * 1000.0,
                "session": 0,
            }
            for i in range(20)
        ]
    )
    kb_res = client.get(
        "/api/market/kbars",
        params={"code": "2330", "region": "TW", "interval": "15m", "start": "2025-12-01", "end": "2026-12-31"},
        headers=_headers(),
    )
    assert kb_res.status_code == 200
    bars = kb_res.json()
    assert len(bars) >= 2
    assert all("vwap" in b for b in bars)

    # 市場與風控端點離線回應檢查
    for path in (
        "/api/contracts/search",
        "/api/market/index-components/IX0001",
        "/api/market/scanners",
        "/api/market/daily-quotes",
        "/api/risk/radar",
        "/api/risk/punish",
        "/api/risk/notice",
        "/api/risk/credit",
        "/api/stream/subscriptions",
    ):
        r = client.get(path, headers=_headers())
        assert r.status_code == 200, f"{path} failed: {r.text}"

    # CSV UTF-8-SIG 匯出（GET 與 POST）
    csv_realized = client.get("/api/export/csv", params={"dataset": "realized"}, headers=_headers())
    assert csv_realized.status_code == 200
    assert csv_realized.content.startswith(b"\xef\xbb\xbf")
    assert "utf-8-sig" in csv_realized.headers["content-type"]
    assert "attachment;" in csv_realized.headers["content-disposition"]

    csv_sql = client.post(
        "/api/export/csv",
        json={"dataset": "sql", "sql": "SELECT 1 AS 欄位A, '台積電' AS 名稱"},
        headers=_headers(),
    )
    assert csv_sql.status_code == 200
    assert csv_sql.content.startswith(b"\xef\xbb\xbf")
    decoded = csv_sql.content.decode("utf-8-sig")
    assert "欄位A,名稱" in decoded
    assert "1,台積電" in decoded


def test_static_dir_spa_and_bootstrap_injection(db_copy: Path, tmp_path: Path) -> None:
    dist = tmp_path / "dist"
    dist.mkdir()
    (dist / "index.html").write_text("<html><head><title>Dahow</title></head><body>OK</body></html>", encoding="utf-8")
    (dist / "app.js").write_text("console.log('ok');", encoding="utf-8")

    cfg = BackendConfig(host="127.0.0.1", port=0, db_path=db_copy, token=TEST_TOKEN, static_dir=dist)
    with TestClient(create_app(cfg)) as tc:
        # 靜態資源可讀取
        js_res = tc.get("/app.js")
        assert js_res.status_code == 200
        assert "console.log" in js_res.text

        # 帶正確 ?token= 時注入 window.__DAHOW_CONFIG__
        idx_res = tc.get("/", params={"token": TEST_TOKEN})
        assert idx_res.status_code == 200
        assert "window.__DAHOW_CONFIG__" in idx_res.text
        assert TEST_TOKEN in idx_res.text

        # 不帶 token 存取 SPA 不洩漏 token
        no_tok = tc.get("/")
        assert no_tok.status_code == 200
        assert TEST_TOKEN not in no_tok.text


def test_cli_startup_json_and_clean_shutdown(db_copy: Path) -> None:
    env = {k: v for k, v in os.environ.items() if k not in {"SJ_API_KEY", "SJ_SEC_KEY"}}
    proc = subprocess.Popen(  # noqa: S603
        [
            sys.executable,
            "-m",
            "dahow_backend",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--db-path",
            str(db_copy),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    try:
        assert proc.stdout is not None
        first_line = proc.stdout.readline().strip()
        info = json.loads(first_line)
        port = int(info["port"])
        token = str(info["token"])
        assert port > 0
        assert len(token) >= 16

        with httpx.Client(base_url=f"http://127.0.0.1:{port}", timeout=5.0) as hc:
            h = hc.get("/api/health")
            assert h.status_code == 200
            assert h.json()["read_only"] is True

            k = hc.get("/api/overview/kpis", headers={"X-Dahow-Token": token})
            assert k.status_code == 200
            _assert_no_win_rate(k.json())
    finally:
        proc.terminate()
        proc.wait(timeout=10)


def test_static_readonly_safety_audit() -> None:
    """靜態程式碼稽核：確保 backend/src 中完全不存在任何下單／憑證／交易回報呼叫。"""
    src_dir = Path(__file__).resolve().parents[1] / "src" / "dahow_backend"
    forbidden_calls = (
        "place_order",
        "update_order",
        "cancel_order",
        "place_comboorder",
        "cancel_comboorder",
        "activate_ca",
        "reserve_stock",
        "reserve_earmarking",
        "subscribe_trade=True",
    )
    for py_file in src_dir.glob("*.py"):
        text = py_file.read_text(encoding="utf-8")
        for forbidden in forbidden_calls:
            assert forbidden not in text, f"{py_file.name} 不可出現禁止的寫入呼叫：{forbidden}"
