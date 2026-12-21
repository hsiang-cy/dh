"""Flet 1.1.4 共用視覺元件、色票、格式化與匯出輔助函式。"""

from __future__ import annotations

import csv
import datetime as dt
import json
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import flet as ft

from storage import taipei_now

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

PAGE_SIZE = 20
LOT_SHARES = 1000
GREEN = ft.Colors.GREEN_700
MONO = "Consolas"
QUOTA_WARN_RATIO = 0.8

type PillColors = tuple[ft.ColorValue, ft.ColorValue, ft.ColorValue | None]

# 台股損益色票：紅賺綠賠
PROFIT_STYLE: PillColors = (ft.Colors.RED_700, ft.Colors.RED_50, ft.Colors.RED_200)
LOSS_STYLE: PillColors = (ft.Colors.GREEN_800, ft.Colors.GREEN_50, ft.Colors.GREEN_200)
NEUTRAL_STYLE: PillColors = (ft.Colors.GREY_700, ft.Colors.GREY_100, ft.Colors.GREY_300)
BLUE_STYLE: PillColors = (ft.Colors.BLUE_800, ft.Colors.BLUE_50, ft.Colors.BLUE_200)
GREEN_STYLE: PillColors = (ft.Colors.GREEN_800, ft.Colors.GREEN_50, ft.Colors.GREEN_200)
PURPLE_STYLE: PillColors = (ft.Colors.PURPLE_800, ft.Colors.PURPLE_50, ft.Colors.PURPLE_200)
ORANGE_STYLE: PillColors = (ft.Colors.ORANGE_800, ft.Colors.ORANGE_50, ft.Colors.ORANGE_200)
WHITE_STYLE: PillColors = (ft.Colors.GREY_800, ft.Colors.WHITE, ft.Colors.GREY_300)
SOFT_GREY_STYLE: PillColors = (ft.Colors.GREY_700, ft.Colors.GREY_100, None)

PNL_FILTERS = {"all": "全部", "win": "僅獲利（> 0）", "loss": "僅虧損（< 0）"}
SORT_OPTIONS = {
    "date_desc": "交易日（新 → 舊）",
    "date_asc": "交易日（舊 → 新）",
    "pnl_desc": "損益（高 → 低）",
    "pnl_asc": "損益（低 → 高）",
    "ratio_desc": "報酬率（高 → 低）",
    "ratio_asc": "報酬率（低 → 高）",
}
SCANNER_LABELS = {
    "ChangePercentRank": "漲跌幅排行",
    "ChangePriceRank": "漲跌價排行",
    "DayRangeRank": "振幅排行",
    "VolumeRank": "成交量排行",
    "AmountRank": "成交額排行",
    "TickCountRank": "成交筆數排行",
}
DAILY_SORT_OPTIONS = {
    "amount_desc": "成交額（高 → 低）",
    "volume_desc": "成交量（高 → 低）",
    "amplitude_desc": "日內振幅（高 → 低）",
    "change_desc": "日內漲幅（高 → 低）",
    "change_asc": "日內跌幅（大 → 小）",
}


class InvalidDateInputError(ValueError):
    """日期欄位輸入格式不合法。"""

    @classmethod
    def invalid_format(cls, label: object) -> InvalidDateInputError:
        """建立日期格式錯誤訊息。"""
        return cls(f"「{label}」格式錯誤，請輸入 YYYY-MM-DD（例如 2026-01-01）")

    @classmethod
    def missing_range(cls) -> InvalidDateInputError:
        """建立缺少同步日期區間錯誤訊息。"""
        return cls("請填寫同步的起始與結束日期（YYYY-MM-DD）")


@dataclass
class PillBadge:
    """可動態更新文字與配色的膠囊標籤元件。"""

    container: ft.Container
    label: ft.Text

    def set_text(self, text: str) -> None:
        """更新標籤顯示文字。"""
        self.label.value = text

    def set_colors(self, colors: PillColors) -> None:
        """更新標籤配色。"""
        fg, bg, border = colors
        self.label.color = fg
        self.container.bgcolor = bg
        self.container.border = ft.Border.all(1, border) if border is not None else None

    def set_active_style(self, text: str, *, active: bool) -> None:
        """更新文字並依啟用狀態切換配色。"""
        self.set_text(text)
        self.set_colors(GREEN_STYLE if active else NEUTRAL_STYLE)


def pnl_style(val: float | None) -> PillColors:
    """依損益或漲跌正負回傳台股紅漲綠跌色票。"""
    if val is None or val == 0:
        return NEUTRAL_STYLE
    return PROFIT_STYLE if val > 0 else LOSS_STYLE


def fmt_money(val: float | None, *, signed: bool = False) -> str:
    """將金額格式化為千分位整數字串。"""
    if val is None:
        return "—"
    return f"{val:+,.0f}" if signed else f"{val:,.0f}"


def fmt_price(val: float | None) -> str:
    """將價格格式化為精簡數值字串。"""
    if val is None:
        return "—"
    return f"{val:,.2f}"


def fmt_pct(val: float | None, *, signed: bool = True) -> str:
    """將百分比格式化為小數點後兩位。"""
    if val is None:
        return "—"
    return f"{val:+.2f}%" if signed else f"{val:.2f}%"


def parse_iso_date(tf: ft.TextField) -> str:
    """驗證並回傳 TextField 中的 YYYY-MM-DD 日期字串。"""
    v = (tf.value or "").strip()
    if not v:
        return ""
    try:
        dt.date.fromisoformat(v)
    except ValueError as ex:
        raise InvalidDateInputError.invalid_format(tf.label) from ex
    return v


def market_session_label() -> tuple[str, PillColors]:
    """依目前台北時間回傳台股／美股時段提示文字與配色。"""
    now = taipei_now()
    weekday = now.weekday()
    mins = now.hour * 60 + now.minute
    tw_open = 9 * 60
    tw_close = 13 * 60 + 30
    if weekday < 5 and tw_open <= mins <= tw_close:  # noqa: PLR2004
        return "台股盤中", PROFIT_STYLE
    us_regular_night = 21 * 60 + 30
    us_regular_morning = 5 * 60
    if mins >= us_regular_night or mins <= us_regular_morning:
        return "台股盤後 · 美股時段", BLUE_STYLE
    return "台股盤後", NEUTRAL_STYLE


def write_csv(path: Path, fields: list[str], rows_out: list[dict[str, Any]]) -> None:
    """以 utf-8-sig 編碼寫出 CSV（相容 Excel 開啟中文）。"""
    with path.open("w", newline="", encoding="utf-8-sig") as f:
        writer = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(rows_out)


def write_json(path: Path, payload: object) -> None:
    """以 UTF-8 格式化輸出 JSON 檔案。"""
    with path.open("w", encoding="utf-8") as f:
        json.dump(payload, f, ensure_ascii=False, indent=2, default=str)


def format_sql_cell(value: object) -> str:
    """格式化 SQL 查詢結果儲存格字串。"""
    if value is None:
        return "—"
    if isinstance(value, bool):
        return str(value)
    if isinstance(value, float):
        return f"{int(value):,}" if value.is_integer() else f"{value:,.2f}"
    if isinstance(value, int):
        return f"{value:,}"
    return str(value)


def card(
    icon: ft.IconData,
    title: str,
    body: ft.Control,
    *,
    trailing: ft.Control | None = None,
) -> ft.Card:
    """建立統一風格的圓角邊框資訊卡片。"""
    head_left: list[ft.Control] = [
        ft.Icon(icon, size=20, color=GREEN),
        ft.Text(title, size=15, weight=ft.FontWeight.BOLD),
    ]
    head_controls: list[ft.Control] = [ft.Row(spacing=8, controls=head_left)]
    if trailing is not None:
        head_controls.append(trailing)
    head = ft.Row(alignment=ft.MainAxisAlignment.SPACE_BETWEEN, controls=head_controls)
    return ft.Card(
        elevation=0,
        shape=ft.RoundedRectangleBorder(radius=12),
        content=ft.Container(
            padding=16,
            border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
            border_radius=12,
            content=ft.Column(spacing=12, controls=[head, body]),
        ),
    )


def make_pill_badge(
    text: str,
    colors: PillColors,
    *,
    icon: ft.IconData | None = None,
    mono: bool = False,
) -> PillBadge:
    """建立含文字參考的膠囊標籤元件。"""
    fg, bg, border = colors
    row: list[ft.Control] = []
    if icon is not None:
        row.append(ft.Icon(icon, size=13, color=fg))
    label = ft.Text(
        text,
        size=11,
        weight=ft.FontWeight.W_500,
        color=fg,
        font_family=MONO if mono else None,
    )
    row.append(label)
    container = ft.Container(
        content=ft.Row(row, spacing=3, tight=True),
        bgcolor=bg,
        border_radius=12,
        padding=ft.Padding(8, 2, 8, 2),
        border=ft.Border.all(1, border) if border is not None else None,
    )
    return PillBadge(container=container, label=label)


def pill(
    text: str,
    colors: PillColors,
    *,
    icon: ft.IconData | None = None,
    mono: bool = False,
) -> ft.Container:
    """建立單純展示用的膠囊標籤。"""
    return make_pill_badge(text, colors, icon=icon, mono=mono).container


def dropdown(
    label: str,
    options: dict[str, str],
    value: str,
    *,
    expand: bool = False,
    on_select: Callable[..., Any] | None = None,
) -> ft.Dropdown:
    """建立下拉選單控制項。"""
    return ft.Dropdown(
        label=label,
        value=value,
        expand=expand,
        on_select=on_select,
        options=[ft.DropdownOption(key=k, text=v) for k, v in options.items()],
    )


def kpi_box(
    title: str,
    main_val: str,
    sub_lines: list[str],
    *,
    value_color: ft.ColorValue = ft.Colors.ON_SURFACE,
) -> ft.Container:
    """建立 KPI 數據指標卡片。"""
    return ft.Container(
        expand=True,
        padding=14,
        border_radius=10,
        bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
        border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
        content=ft.Column(
            spacing=4,
            controls=[
                ft.Text(title, size=12, color=ft.Colors.GREY_600, weight=ft.FontWeight.W_500),
                ft.Text(main_val, size=20, weight=ft.FontWeight.BOLD, color=value_color, font_family=MONO),
                *[ft.Text(line, size=11, color=ft.Colors.GREY_600) for line in sub_lines],
            ],
        ),
    )


def empty_state(icon: ft.IconData, title: str, sub: str) -> ft.Container:
    """建立空白資料提示畫面。"""
    return ft.Container(
        expand=True,
        alignment=ft.Alignment(0, 0),
        padding=32,
        content=ft.Column(
            horizontal_alignment=ft.CrossAxisAlignment.CENTER,
            spacing=8,
            tight=True,
            controls=[
                ft.Icon(icon, size=44, color=ft.Colors.GREY_400),
                ft.Text(title, size=14, weight=ft.FontWeight.W_500, color=ft.Colors.GREY_600),
                ft.Text(sub, size=12, color=ft.Colors.GREY_500),
            ],
        ),
    )
