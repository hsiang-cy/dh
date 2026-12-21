"""共用後端組態、預設資料庫路徑解析、市場時段判定與敏感資訊過濾。"""

from __future__ import annotations

import datetime as dt
import os
import secrets
from dataclasses import dataclass
from pathlib import Path
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

# 台灣證券市場固定使用 UTC+8（無日光節約時間）
TAIPEI_TZ = dt.timezone(dt.timedelta(hours=8))

# 預設每日 API 查詢流量限制與保護閾值（80%）
DEFAULT_USAGE_LIMIT_MB = 500.0
USAGE_WARNING_RATIO = 0.80

# 僅允許綁定本機回環位址（嚴格禁止 0.0.0.0）
ALLOWED_BIND_HOSTS: frozenset[str] = frozenset({"127.0.0.1", "localhost", "::1"})

_TW_PRE_OPEN_START = (8, 30)
_TW_INTRADAY_START = (9, 0)
_TW_INTRADAY_END = (13, 30)
_TW_AFTER_HOURS_END = (14, 30)
_TW_TRADING_LIMITS_START = (8, 30)
_TW_TRADING_LIMITS_END = (15, 0)
_WEEKEND_START = 5

_US_PRE_START = (4, 0)
_US_REG_START = (9, 30)
_US_REG_END = (16, 0)
_US_AFTER_END = (20, 0)
_US_SUNDAY = 6
_US_SATURDAY = 5


class InvalidBindHostError(ValueError):
    """拒絕綁定非本機回環位址。"""

    def __init__(self, host: str) -> None:
        """建立不安全綁定位址錯誤訊息。"""
        super().__init__(f"基於安全原則，後端僅允許綁定本機位址（127.0.0.1 / localhost），禁止綁定：{host}")


def taipei_now() -> dt.datetime:
    """回傳目前台北時間（UTC+8）。"""
    return dt.datetime.now(tz=TAIPEI_TZ)


def taipei_today() -> dt.date:
    """回傳今日台北日期（UTC+8）。"""
    return taipei_now().date()


def resolve_default_db_path() -> Path:
    """解析預設 SQLite 資料庫路徑。

    優先順序：
    1. 環境變數 `DAHOW_DB_PATH`
    2. 相對工作區根目錄之 `../flet/data/dahow.db`（由 `backend/src/dahow_backend/config.py` 向上 3 層）
    """
    env_path = os.environ.get("DAHOW_DB_PATH", "").strip()
    if env_path:
        return Path(env_path).expanduser().resolve()
    repo_root = Path(__file__).resolve().parents[3]
    return (repo_root / "flet" / "data" / "dahow.db").resolve()


def is_tw_trading_limits_window(now: dt.datetime | None = None) -> bool:
    """判斷目前是否位於台股 `trading_limits()` 可查詢時段（週一至週五 08:30-15:00 台北時間）。"""
    cur = now.astimezone(TAIPEI_TZ) if now is not None else taipei_now()
    if cur.weekday() >= _WEEKEND_START:
        return False
    hm = (cur.hour, cur.minute)
    return _TW_TRADING_LIMITS_START <= hm <= _TW_TRADING_LIMITS_END


def _classify_tw_session(tw_now: dt.datetime) -> str:
    if tw_now.weekday() >= _WEEKEND_START:
        return "closed"
    tw_hm = (tw_now.hour, tw_now.minute)
    if _TW_PRE_OPEN_START <= tw_hm < _TW_INTRADAY_START:
        return "pre_open"
    if _TW_INTRADAY_START <= tw_hm <= _TW_INTRADAY_END:
        return "intraday"
    if _TW_INTRADAY_END < tw_hm <= _TW_AFTER_HOURS_END:
        return "after_hours"
    return "closed"


def _classify_us_session(tw_now: dt.datetime) -> str:
    try:
        us_tz: dt.tzinfo = ZoneInfo("America/New_York")
    except ZoneInfoNotFoundError:
        us_tz = dt.timezone(dt.timedelta(hours=-5))
    us_now = tw_now.astimezone(us_tz)
    us_hm = (us_now.hour, us_now.minute)
    us_wd = us_now.weekday()

    if us_wd == _US_SATURDAY or (us_wd == _US_SUNDAY and us_hm < _US_AFTER_END):
        return "closed"
    if us_wd == _US_SUNDAY:
        return "overnight"
    if _US_PRE_START <= us_hm < _US_REG_START:
        return "pre_market"
    if _US_REG_START <= us_hm < _US_REG_END:
        return "regular"
    if _US_REG_END <= us_hm < _US_AFTER_END:
        return "after_hours"
    return "overnight"


def get_market_sessions(now: dt.datetime | None = None) -> dict[str, str]:
    """估算目前台股與美股之市場時段標籤（供前端頂部狀態列顯示）。"""
    tw_now = now.astimezone(TAIPEI_TZ) if now is not None else taipei_now()
    return {
        "tw": _classify_tw_session(tw_now),
        "us": _classify_us_session(tw_now),
    }


def has_shioaji_credentials() -> bool:
    """檢查目前環境是否已提供 Shioaji API Key 與 Secret Key（不回傳其內容）。"""
    return bool(os.environ.get("SJ_API_KEY", "").strip() and os.environ.get("SJ_SEC_KEY", "").strip())


def sanitize_error_message(message: str) -> str:
    """過濾錯誤訊息中任何可能的金鑰字串，避免敏感資訊外洩至日誌或 HTTP 回應。"""
    cleaned = message
    for env_key in ("SJ_API_KEY", "SJ_SEC_KEY"):
        secret = os.environ.get(env_key, "").strip()
        if secret and secret in cleaned:
            cleaned = cleaned.replace(secret, "[REDACTED]")
    return cleaned


@dataclass(frozen=True)
class BackendConfig:
    """後端伺服器執行設定。"""

    host: str = "127.0.0.1"
    port: int = 0
    db_path: Path | None = None
    token: str | None = None
    static_dir: Path | None = None
    dev_no_auth: bool = False

    def resolved_db_path(self) -> Path:
        """取得最終生效的 SQLite 資料庫路徑。"""
        if self.db_path is not None:
            return self.db_path.expanduser().resolve()
        return resolve_default_db_path()

    def resolved_token(self) -> str:
        """取得最終生效的本機存取權杖（dev_no_auth 模式回傳空字串）。"""
        if self.dev_no_auth:
            return ""
        if self.token is not None:
            return self.token
        env_token = os.environ.get("DAHOW_BACKEND_TOKEN", "").strip()
        if env_token:
            return env_token
        return secrets.token_urlsafe(32)

    def validate(self) -> None:
        """驗證綁定位址與安全性設定。"""
        if self.host not in ALLOWED_BIND_HOSTS:
            raise InvalidBindHostError(self.host)
