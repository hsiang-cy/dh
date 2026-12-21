"""永豐金證券交易歷史分析桌面工具（Flet 1.x + SQLite 快取 + DuckDB 2.0+ 分析引擎）。"""

from __future__ import annotations

import asyncio
import csv
import datetime as dt
import json
import sys
import time
from pathlib import Path
from typing import Any

# 確保無論從專案根目錄或 src/ 啟動都能匯入同層模組
_SRC_DIR = str(Path(__file__).resolve().parent)
if _SRC_DIR not in sys.path:
    sys.path.insert(0, _SRC_DIR)

import flet as ft

from analytics import DUCKDB_VERSION, SQL_PRESETS, AnalyticsEngine
from shioaji_client import ShioajiSyncClient, SyncReport
from storage import Storage

PAGE_SIZE = 20
GREEN = ft.Colors.GREEN_700
MONO = "Consolas"

# 台股損益色票：紅賺綠賠
PROFIT_STYLE = (ft.Colors.RED_700, ft.Colors.RED_50, ft.Colors.RED_200)
LOSS_STYLE = (ft.Colors.GREEN_800, ft.Colors.GREEN_50, ft.Colors.GREEN_200)
NEUTRAL_STYLE = (ft.Colors.GREY_700, ft.Colors.GREY_100, ft.Colors.GREY_300)

PNL_FILTERS = {"all": "全部", "win": "僅獲利（> 0）", "loss": "僅虧損（< 0）"}
SORT_OPTIONS = {
    "date_desc": "交易日（新 → 舊）",
    "date_asc": "交易日（舊 → 新）",
    "pnl_desc": "損益（高 → 低）",
    "pnl_asc": "損益（低 → 高）",
    "ratio_desc": "報酬率（高 → 低）",
    "ratio_asc": "報酬率（低 → 高）",
}


def pnl_style(val: float) -> tuple[str, str, str]:
    if val > 0:
        return PROFIT_STYLE
    if val < 0:
        return LOSS_STYLE
    return NEUTRAL_STYLE


def fmt_money(val: float | None, signed: bool = False) -> str:
    if val is None:
        return "—"
    return f"{val:+,.0f}" if signed else f"{val:,.0f}"


def fmt_pct(val: float | None, signed: bool = True) -> str:
    if val is None:
        return "—"
    return f"{val:+.2f}%" if signed else f"{val:.2f}%"


def parse_iso_date(tf: ft.TextField) -> str:
    v = (tf.value or "").strip()
    if not v:
        return ""
    try:
        dt.date.fromisoformat(v)
    except ValueError as ex:
        raise ValueError(f"「{tf.label}」格式錯誤，請輸入 YYYY-MM-DD（例如 2026-01-01）") from ex
    return v


# ---------------- 共用小元件（沿用逢甲圖書館 / PDF 工具卡片風格） ----------------
def card(
    icon,
    title: str,
    body: ft.Control,
    trailing: ft.Control | None = None,
    badge: ft.Control | None = None,
    expand: bool = False,
) -> ft.Card:
    head_left: list[ft.Control] = [
        ft.Icon(icon, size=20, color=GREEN),
        ft.Text(title, size=15, weight=ft.FontWeight.BOLD),
    ]
    if badge:
        head_left.append(badge)
    head = ft.Row(
        alignment=ft.MainAxisAlignment.SPACE_BETWEEN,
        controls=[ft.Row(spacing=8, controls=head_left)] + ([trailing] if trailing else []),
    )
    return ft.Card(
        elevation=0,
        expand=expand,
        shape=ft.RoundedRectangleBorder(radius=12),
        content=ft.Container(
            padding=16,
            border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
            border_radius=12,
            content=ft.Column(spacing=12, expand=expand, controls=[head, body]),
        ),
    )


def pill(text: str, fg, bg, border=None, icon=None, mono: bool = False) -> ft.Container:
    row: list[ft.Control] = []
    if icon:
        row.append(ft.Icon(icon, size=13, color=fg))
    row.append(
        ft.Text(
            text,
            size=11,
            weight=ft.FontWeight.W_500,
            color=fg,
            font_family=MONO if mono else None,
        )
    )
    return ft.Container(
        content=ft.Row(row, spacing=3, tight=True),
        bgcolor=bg,
        border_radius=12,
        padding=ft.Padding(8, 2, 8, 2),
        border=ft.Border.all(1, border) if border else None,
    )


def dropdown(label: str, options: dict[str, str], value: str, width=None, expand: bool = False, on_select=None):
    return ft.Dropdown(
        label=label,
        value=value,
        width=width,
        expand=expand,
        on_select=on_select,
        options=[ft.DropdownOption(key=k, text=v) for k, v in options.items()],
    )


def kpi_box(title: str, main_val: str, sub_lines: list[str], value_color=ft.Colors.ON_SURFACE) -> ft.Container:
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


def empty_state(icon, title: str, sub: str) -> ft.Container:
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


async def main(page: ft.Page):
    page.title = "永豐金交易歷史分析工具"
    page.window.width = 1340
    page.window.height = 880
    page.window.min_width = 1040
    page.window.min_height = 700
    page.padding = 20
    page.theme_mode = ft.ThemeMode.LIGHT
    page.theme = ft.Theme(color_scheme_seed=ft.Colors.GREEN, use_material3=True)

    storage = Storage()
    analytics = AnalyticsEngine(storage.db_path)
    sync_client = ShioajiSyncClient()

    file_picker = ft.FilePicker()
    page.services.append(file_picker)
    loop = asyncio.get_running_loop()

    today = dt.date.today()
    default_start = (today - dt.timedelta(days=365)).isoformat()
    default_end = today.isoformat()

    st: dict[str, Any] = {
        "mode": "overview",       # overview | realized | positions | sql
        "busy": False,
        "realized_rows": [],
        "realized_page": 0,
        "positions": [],
        "settlements": [],
        "sql_cols": [],
        "sql_rows": [],
        "sql_ms": 0.0,
    }

    def show_snack(message: str, is_error: bool = False):
        snack = ft.SnackBar(
            content=ft.Text(message),
            bgcolor=ft.Colors.ERROR if is_error else ft.Colors.GREEN_800,
        )
        page.overlay.append(snack)
        snack.open = True
        page.update()

    # ================= 頂部標題 =================
    cache_pill = pill("SQLite 0 筆", ft.Colors.GREEN_800, ft.Colors.GREEN_50, ft.Colors.GREEN_200, ft.Icons.STORAGE_ROUNDED)
    duckdb_pill = pill(f"DuckDB {DUCKDB_VERSION}", ft.Colors.BLUE_800, ft.Colors.BLUE_50, ft.Colors.BLUE_200, ft.Icons.ANALYTICS_OUTLINED, mono=True)
    balance_pill = pill("餘額 —", ft.Colors.GREY_700, ft.Colors.GREY_100, ft.Colors.GREY_300, ft.Icons.ACCOUNT_BALANCE_WALLET_OUTLINED, mono=True)

    header = ft.Row(
        alignment=ft.MainAxisAlignment.SPACE_BETWEEN,
        vertical_alignment=ft.CrossAxisAlignment.CENTER,
        controls=[
            ft.Row(
                spacing=12,
                vertical_alignment=ft.CrossAxisAlignment.CENTER,
                controls=[
                    ft.Container(
                        content=ft.Icon(ft.Icons.QUERY_STATS_ROUNDED, size=24, color=ft.Colors.ON_PRIMARY),
                        bgcolor=GREEN,
                        border_radius=10,
                        padding=8,
                    ),
                    ft.Column(
                        spacing=2,
                        controls=[
                            ft.Text("永豐金交易歷史分析工具", size=20, weight=ft.FontWeight.BOLD),
                            ft.Text(
                                "Shioaji 唯讀同步 · SQLite 本地增量快取 · DuckDB 2.0+ 分析 · 匯出 CSV",
                                size=12,
                                color=ft.Colors.GREY_600,
                            ),
                        ],
                    ),
                ],
            ),
            ft.Row(spacing=8, controls=[balance_pill, cache_pill, duckdb_pill]),
        ],
    )

    # ================= 左側：模式切換 =================
    mode_seg = ft.SegmentedButton(
        selected=["overview"],
        show_selected_icon=False,
        expand=True,
        segments=[
            ft.Segment(value="overview", label=ft.Text("總覽")),
            ft.Segment(value="realized", label=ft.Text("已實現")),
            ft.Segment(value="positions", label=ft.Text("持股")),
            ft.Segment(value="sql", label=ft.Text("SQL")),
        ],
    )

    # ================= 左側：同步卡片 =================
    start_tf = ft.TextField(label="起始日期", value=default_start, expand=True, text_style=ft.TextStyle(font_family=MONO, size=13))
    end_tf = ft.TextField(label="結束日期", value=default_end, expand=True, text_style=ft.TextStyle(font_family=MONO, size=13))

    def apply_date_preset(days: int | None, ytd: bool = False):
        end_d = dt.date.today()
        if ytd:
            start_d = dt.date(end_d.year, 1, 1)
        else:
            start_d = end_d - dt.timedelta(days=days or 365)
        start_tf.value = start_d.isoformat()
        end_tf.value = end_d.isoformat()
        refresh_view()

    preset_row = ft.Row(
        wrap=True,
        spacing=6,
        run_spacing=6,
        controls=[
            ft.Chip(label=ft.Text("近 3 個月", size=11), on_click=lambda _: apply_date_preset(90)),
            ft.Chip(label=ft.Text("今年以來", size=11), on_click=lambda _: apply_date_preset(None, ytd=True)),
            ft.Chip(label=ft.Text("近 1 年", size=11), on_click=lambda _: apply_date_preset(365)),
            ft.Chip(label=ft.Text("近 3 年", size=11), on_click=lambda _: apply_date_preset(365 * 3)),
        ],
    )

    cb_details = ft.Checkbox(label="同步逐筆買入明細（手續費、稅、持有天數）", value=True)
    cb_positions = ft.Checkbox(label="同步目前持股、買入明細與交割款", value=True)
    cb_force = ft.Checkbox(label="強制重抓（忽略 SQLite 已快取區間）", value=False)

    progress_bar = ft.ProgressBar(value=0, visible=False, color=GREEN)
    status_text = ft.Text("已從 SQLite 本地快取載入", size=12, color=ft.Colors.GREY_600)
    cache_info_text = ft.Text("", size=11, color=ft.Colors.GREY_500)

    stop_btn = ft.OutlinedButton(
        "停止",
        icon=ft.Icons.STOP_ROUNDED,
        visible=False,
        on_click=lambda _: sync_client.cancel_event.set(),
    )

    sync_btn = ft.FilledButton(
        content=ft.Row(
            alignment=ft.MainAxisAlignment.CENTER,
            spacing=8,
            controls=[ft.Icon(ft.Icons.SYNC_ROUNDED, size=20), ft.Text("同步最新資料", size=14, weight=ft.FontWeight.BOLD)],
        ),
        height=44,
        expand=True,
    )

    def confirm_clear_cache(_):
        def do_clear(_):
            dlg.open = False
            storage.clear_all_cache()
            refresh_view()
            show_snack("已清空 SQLite 本地快取")

        dlg = ft.AlertDialog(
            title=ft.Text("清空本地快取？", weight=ft.FontWeight.BOLD),
            content=ft.Text("這只會清除本地 SQLite 快取（不會影響券商帳戶），之後需重新同步。", size=13),
            actions=[
                ft.TextButton("取消", on_click=lambda _: (setattr(dlg, "open", False), page.update())),
                ft.FilledButton("確認清空", on_click=do_clear),
            ],
        )
        page.overlay.append(dlg)
        dlg.open = True
        page.update()

    clear_cache_btn = ft.TextButton("清空快取", icon=ft.Icons.DELETE_SWEEP_OUTLINED, on_click=confirm_clear_cache)

    sync_card = card(
        ft.Icons.CLOUD_SYNC_ROUNDED,
        "資料同步（SQLite 快取）",
        ft.Column(
            spacing=10,
            controls=[
                ft.Row([start_tf, ft.Text("～"), end_tf], spacing=6),
                preset_row,
                cb_details,
                cb_positions,
                cb_force,
                ft.Row([sync_btn, stop_btn], spacing=8),
                progress_bar,
                status_text,
                ft.Divider(height=1),
                cache_info_text,
            ],
        ),
        trailing=clear_cache_btn,
    )

    # ================= 左側：篩選卡片 =================
    kw_tf = ft.TextField(
        label="標的代碼或名稱",
        hint_text="例如 00947、0050、台積電",
        prefix_icon=ft.Icons.SEARCH_ROUNDED,
    )
    pnl_dd = dropdown("損益方向", PNL_FILTERS, "all", expand=True)
    sort_dd = dropdown("排序方式", SORT_OPTIONS, "date_desc", expand=True)

    apply_filter_btn = ft.FilledTonalButton("套用篩選", icon=ft.Icons.FILTER_LIST_ROUNDED, expand=True)
    reset_filter_btn = ft.TextButton("重設")

    filter_card = card(
        ft.Icons.TUNE_ROUNDED,
        "檢視篩選",
        ft.Column(
            spacing=10,
            controls=[
                kw_tf,
                pnl_dd,
                sort_dd,
                ft.Row([apply_filter_btn, reset_filter_btn], spacing=8),
            ],
        ),
    )

    # ================= 右側：主內容卡片 =================
    right_title = ft.Text("總覽分析", size=15, weight=ft.FontWeight.BOLD)
    right_icon = ft.Icon(ft.Icons.INSIGHTS_ROUNDED, size=20, color=GREEN)
    count_badge = pill("0 筆", ft.Colors.GREY_600, ft.Colors.GREY_100, ft.Colors.GREY_300)
    export_btn = ft.FilledTonalButton("匯出 CSV", icon=ft.Icons.DOWNLOAD_ROUNDED)

    main_body = ft.Column(spacing=12, expand=True, scroll=ft.ScrollMode.ADAPTIVE)

    # 已實現分頁控制列
    page_text = ft.Text("", size=12, color=ft.Colors.GREY_600)
    prev_btn = ft.IconButton(icon=ft.Icons.CHEVRON_LEFT_ROUNDED, tooltip="上一頁", disabled=True)
    next_btn = ft.IconButton(icon=ft.Icons.CHEVRON_RIGHT_ROUNDED, tooltip="下一頁", disabled=True)
    pager = ft.Row([prev_btn, page_text, next_btn], alignment=ft.MainAxisAlignment.CENTER, visible=False)

    # DuckDB SQL 分析台控制項
    sql_input = ft.TextField(
        multiline=True,
        min_lines=5,
        max_lines=10,
        expand=True,
        value=SQL_PRESETS["monthly"][1],
        text_style=ft.TextStyle(font_family=MONO, size=12),
        hint_text="輸入唯讀 DuckDB SQL（可用視圖：v_realized_trades, profit_loss, profit_loss_details, positions, position_details, contracts, settlements）",
    )
    sql_status = ft.Text("", size=12, color=ft.Colors.GREY_600)
    sql_result_holder = ft.Column(spacing=8)

    def set_count(text: str, active: bool = True):
        count_badge.content.controls[-1].value = text
        count_badge.content.controls[-1].color = ft.Colors.GREEN_800 if active else ft.Colors.GREY_600
        count_badge.bgcolor = ft.Colors.GREEN_50 if active else ft.Colors.GREY_100
        count_badge.border = ft.Border.all(1, ft.Colors.GREEN_200 if active else ft.Colors.GREY_300)

    def update_cache_badges():
        stats = storage.get_cache_stats()
        pl_cnt = stats["profit_loss_count"]
        pld_cnt = stats["profit_loss_detail_count"]
        pos_cnt = stats["positions_count"]
        cache_pill.content.controls[-1].value = f"SQLite {pl_cnt} 筆 / 持股 {pos_cnt}"

        bal = stats["last_balance"]
        if bal:
            balance_pill.content.controls[-1].value = f"餘額 ${float(bal):,.0f}"
        else:
            balance_pill.content.controls[-1].value = "餘額 —"

        parts = [f"已快取：{pl_cnt} 筆已實現（{pld_cnt} 筆含買入明細）、{pos_cnt} 檔持股"]
        if stats["min_date"] and stats["max_date"]:
            parts.append(f"資料涵蓋：{stats['min_date']} ~ {stats['max_date']}")
        if stats["last_sync_at"]:
            parts.append(f"上次同步：{stats['last_sync_at']}")
        if stats["last_usage_mb"] and stats["last_usage_limit_mb"]:
            parts.append(f"Shioaji 今日流量：{stats['last_usage_mb']} / {stats['last_usage_limit_mb']} MB")
        cache_info_text.value = "\n".join(parts)

    def current_filters() -> tuple[str, str, str, str, str]:
        s = parse_iso_date(start_tf)
        e = parse_iso_date(end_tf)
        return s, e, (kw_tf.value or "").strip(), pnl_dd.value or "all", sort_dd.value or "date_desc"

    # ---------------- 視圖 1：總覽分析 ----------------
    def render_overview():
        s, e, kw, pf, _ = current_filters()
        kpis = analytics.get_overview_kpis(s, e, kw, pf)
        monthly = analytics.get_monthly_pnl(s, e, kw, pf)
        ranking = analytics.get_symbol_ranking(s, e, kw, pf)

        right_icon.icon = ft.Icons.INSIGHTS_ROUNDED
        right_title.value = "總覽分析（DuckDB 2.0+）"
        set_count(f"{kpis['trade_count']} 筆已實現", kpis["trade_count"] > 0)
        pager.visible = False
        main_body.controls.clear()

        if kpis["trade_count"] == 0 and kpis["pos_count"] == 0:
            main_body.controls.append(
                empty_state(
                    ft.Icons.CLOUD_DOWNLOAD_OUTLINED,
                    "本地 SQLite 尚無交易資料",
                    "請點擊左側「同步最新資料」，系統會抓取並快取於本地 SQLite，之後開啟即免重抓。",
                )
            )
            return

        # KPI 卡片列
        pl_fg, _, _ = pnl_style(kpis["total_pnl"])
        pos_total_with_div = kpis["pos_pnl"] + kpis["pos_ex_div"]
        pos_fg, _, _ = pnl_style(kpis["pos_pnl"])
        pf_str = f"{kpis['profit_factor']:.2f}" if kpis["profit_factor"] is not None else "∞"
        hold_str = f"{kpis['avg_holding_days']:.1f} 天" if kpis["avg_holding_days"] is not None else "—"
        bal_str = storage.get_meta().get("last_balance", "")
        bal_disp = f"${float(bal_str):,.0f}" if bal_str else "—"

        kpi_row = ft.Row(
            spacing=10,
            vertical_alignment=ft.CrossAxisAlignment.START,
            controls=[
                kpi_box(
                    "已實現總損益",
                    fmt_money(kpis["total_pnl"], signed=True),
                    [
                        f"報酬率：{fmt_pct(kpis['total_return_pct'])}",
                        f"成本 {fmt_money(kpis['total_cost'])} → 賣出 {fmt_money(kpis['total_sell_amount'])}",
                    ],
                    value_color=pl_fg,
                ),
                kpi_box(
                    "勝率 / 盈虧比",
                    f"{kpis['win_rate']:.1f}%",
                    [
                        f"獲利 {kpis['win_count']} 筆 / 虧損 {kpis['loss_count']} 筆",
                        f"盈虧比 {pf_str} · 平均持有 {hold_str}",
                    ],
                    value_color=ft.Colors.BLUE_800,
                ),
                kpi_box(
                    f"目前持股未實現（{kpis['pos_count']} 檔）",
                    fmt_money(kpis["pos_pnl"], signed=True),
                    [
                        f"累計除息 +{fmt_money(kpis['pos_ex_div'])} · 含息 {fmt_money(pos_total_with_div, signed=True)}",
                        f"市值 {fmt_money(kpis['pos_mv'])}（成本 {fmt_money(kpis['pos_cost'])}）",
                    ],
                    value_color=pos_fg,
                ),
                kpi_box(
                    "交易稅費 / 帳戶餘額",
                    bal_disp,
                    [
                        f"已實現手續費 {fmt_money(kpis['total_fee'])} · 交易稅 {fmt_money(kpis['total_tax'])}",
                        f"持倉買入手續費 {fmt_money(kpis['pos_fee'])}",
                    ],
                    value_color=ft.Colors.GREEN_800,
                ),
            ],
        )
        main_body.controls.append(kpi_row)

        # 月度損益走勢視覺化
        if monthly:
            max_abs = max((abs(m["pnl"]) for m in monthly), default=1.0) or 1.0
            month_rows: list[ft.Control] = []
            for m in monthly:
                val = float(m["pnl"])
                fg, bg, bd = pnl_style(val)
                bar_w = max(6, int(220 * (abs(val) / max_abs)))
                month_rows.append(
                    ft.Row(
                        vertical_alignment=ft.CrossAxisAlignment.CENTER,
                        spacing=10,
                        controls=[
                            ft.Text(m["month"], width=72, size=12, font_family=MONO, weight=ft.FontWeight.W_600),
                            ft.Container(
                                width=230,
                                height=14,
                                border_radius=4,
                                bgcolor=ft.Colors.GREY_100,
                                alignment=ft.Alignment(-1, 0),
                                content=ft.Container(
                                    width=bar_w,
                                    height=14,
                                    border_radius=4,
                                    bgcolor=ft.Colors.RED_400 if val >= 0 else ft.Colors.GREEN_600,
                                ),
                            ),
                            ft.Text(
                                fmt_money(val, signed=True),
                                width=95,
                                size=12,
                                font_family=MONO,
                                weight=ft.FontWeight.BOLD,
                                color=fg,
                                text_align=ft.TextAlign.RIGHT,
                            ),
                            ft.Text(
                                f"累計 {fmt_money(m['cum_pnl'], signed=True)}",
                                width=120,
                                size=11,
                                font_family=MONO,
                                color=ft.Colors.GREY_700,
                                text_align=ft.TextAlign.RIGHT,
                            ),
                            pill(f"{m['trades']} 筆 · 勝率 {m['win_rate']:.0f}%", fg, bg, bd),
                        ],
                    )
                )
            main_body.controls.append(
                card(
                    ft.Icons.BAR_CHART_ROUNDED,
                    "月度已實現損益趨勢",
                    ft.Column(spacing=6, controls=month_rows),
                )
            )

        # 各標的損益排行
        if ranking:
            rank_rows = []
            for r in ranking:
                fg, bg, bd = pnl_style(r["pnl"])
                hold_txt = f"{r['avg_holding_days']:.0f}天" if r["avg_holding_days"] is not None else "—"
                rank_rows.append(
                    ft.DataRow(
                        cells=[
                            ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                            ft.DataCell(ft.Text(str(r["trades"]), size=12, font_family=MONO)),
                            ft.DataCell(ft.Text(f"{int(r['shares']):,}", size=12, font_family=MONO)),
                            ft.DataCell(ft.Text(fmt_money(r["buy_cost"]), size=12, font_family=MONO)),
                            ft.DataCell(ft.Text(fmt_money(r["pnl"], signed=True), size=12, font_family=MONO, color=fg, weight=ft.FontWeight.BOLD)),
                            ft.DataCell(pill(fmt_pct(r["return_pct"]), fg, bg, bd, mono=True)),
                            ft.DataCell(ft.Text(f"{r['win_rate']:.0f}%", size=12, font_family=MONO)),
                            ft.DataCell(ft.Text(hold_txt, size=12, font_family=MONO)),
                            ft.DataCell(ft.Text(fmt_money(r["fees_and_tax"]), size=12, font_family=MONO)),
                        ]
                    )
                )
            table = ft.DataTable(
                column_spacing=18,
                heading_row_height=36,
                data_row_min_height=36,
                columns=[
                    ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                    ft.DataColumn(ft.Text("筆數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("總股數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("投入成本", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("已實現損益", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("報酬率", size=12, weight=ft.FontWeight.BOLD)),
                    ft.DataColumn(ft.Text("勝率", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("均持有", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                    ft.DataColumn(ft.Text("稅費", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ],
                rows=rank_rows,
            )
            main_body.controls.append(
                card(
                    ft.Icons.LEADERBOARD_ROUNDED,
                    f"各標的損益排行（共 {len(ranking)} 檔）",
                    ft.Row([table], scroll=ft.ScrollMode.AUTO),
                )
            )

    # ---------------- 視圖 2：已實現明細 ----------------
    def render_realized(reset_page: bool = False):
        if reset_page:
            s, e, kw, pf, sb = current_filters()
            st["realized_rows"] = analytics.get_realized_trades(s, e, kw, pf, sb)
            st["realized_page"] = 0

        rows = st["realized_rows"]
        right_icon.icon = ft.Icons.RECEIPT_LONG_ROUNDED
        right_title.value = "已實現交易明細（點開查看對應買入成本與稅費）"
        set_count(f"{len(rows):,} 筆", len(rows) > 0)
        main_body.controls.clear()

        if not rows:
            pager.visible = False
            main_body.controls.append(
                empty_state(ft.Icons.SEARCH_OFF_ROUNDED, "找不到符合條件的已實現交易", "請調整日期/篩選條件，或點擊左側同步最新資料。")
            )
            return

        total_pages = max(1, -(-len(rows) // PAGE_SIZE))
        p = max(0, min(st["realized_page"], total_pages - 1))
        st["realized_page"] = p
        chunk = rows[p * PAGE_SIZE : (p + 1) * PAGE_SIZE]
        details_by_pl = analytics.get_realized_trade_details_batch([int(r["id"]) for r in chunk])

        for r in chunk:
            fg, bg, bd = pnl_style(r["pnl"])
            ratio_pct = r["pr_ratio"] * 100.0
            tags = [
                pill(r["date"], ft.Colors.GREY_800, ft.Colors.WHITE, ft.Colors.GREY_300, mono=True),
                pill(f"{int(r['quantity']):,} 股", ft.Colors.BLUE_800, ft.Colors.BLUE_50, ft.Colors.BLUE_200, mono=True),
                pill(f"賣出 {r['sell_price']:g}", ft.Colors.GREY_700, ft.Colors.GREY_100, ft.Colors.GREY_300, mono=True),
                pill(f"{fmt_money(r['pnl'], signed=True)} ({ratio_pct:+.2f}%)", fg, bg, bd, mono=True),
            ]
            if r["holding_days"] is not None:
                tags.append(pill(f"持有 {int(r['holding_days'])} 天", ft.Colors.PURPLE_800, ft.Colors.PURPLE_50, ft.Colors.PURPLE_200))
            if r["total_fee"] or r["total_tax"]:
                tags.append(pill(f"稅費 {fmt_money(r['total_fee'] + r['total_tax'])}", ft.Colors.GREY_700, ft.Colors.GREY_100))

            detail_rows = details_by_pl.get(int(r["id"]), [])
            if detail_rows:
                detail_controls: list[ft.Control] = [
                    ft.Row(
                        spacing=12,
                        controls=[
                            ft.Text(f"買入日 {d['buy_date']}", size=11, font_family=MONO, width=118),
                            ft.Text(f"{int(d['quantity']):,} 股", size=11, font_family=MONO, width=78),
                            ft.Text(f"買價 {d['buy_price']:g}", size=11, font_family=MONO, width=82),
                            ft.Text(f"成本 {fmt_money(d['cost'])}", size=11, font_family=MONO, width=110),
                            ft.Text(f"費 {fmt_money(d['fee'])} / 稅 {fmt_money(d['tax'])}", size=11, font_family=MONO, width=130),
                            ft.Text(f"委託 {d['dseq']}", size=11, font_family=MONO, color=ft.Colors.GREY_600),
                        ],
                    )
                    for d in detail_rows
                ]
            else:
                detail_controls = [
                    ft.Text("尚未同步買入明細（可勾選左側「同步逐筆買入明細」後重新同步）", size=11, color=ft.Colors.GREY_500)
                ]

            tile = ft.Container(
                border_radius=8,
                bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
                border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
                content=ft.ExpansionTile(
                    title=ft.Row(
                        spacing=8,
                        wrap=True,
                        controls=[
                            ft.Text(f"{r['code']} {r['name']}", size=14, weight=ft.FontWeight.W_600),
                            ft.Text(f"#{r['dseq']}", size=11, font_family=MONO, color=ft.Colors.GREY_500),
                        ],
                    ),
                    subtitle=ft.Container(padding=ft.Padding(0, 4, 0, 0), content=ft.Row(tags, wrap=True, spacing=6, run_spacing=4)),
                    controls=[
                        ft.Container(
                            padding=ft.Padding(16, 4, 16, 12),
                            content=ft.Column(spacing=4, controls=detail_controls),
                        )
                    ],
                ),
            )
            main_body.controls.append(tile)

        page_text.value = f"第 {p + 1} / {total_pages} 頁（共 {len(rows):,} 筆）"
        prev_btn.disabled = p <= 0
        next_btn.disabled = p + 1 >= total_pages
        pager.visible = total_pages > 1

    # ---------------- 視圖 3：目前持股 ----------------
    def render_positions():
        _, _, kw, _, _ = current_filters()
        positions, settlements = analytics.get_positions_with_details(kw)
        st["positions"] = positions
        st["settlements"] = settlements

        right_icon.icon = ft.Icons.PIE_CHART_ROUNDED
        right_title.value = "目前持股與逐筆買入紀錄"
        set_count(f"{len(positions)} 檔持股", len(positions) > 0)
        pager.visible = False
        main_body.controls.clear()

        # 交割款列
        if settlements:
            s_pills = [
                pill(
                    f"T+{s['t_day']} ({s['date']}): {fmt_money(s['amount'], signed=True)}",
                    ft.Colors.BLUE_800 if s["amount"] else ft.Colors.GREY_700,
                    ft.Colors.BLUE_50 if s["amount"] else ft.Colors.GREY_100,
                    ft.Colors.BLUE_200 if s["amount"] else ft.Colors.GREY_300,
                    mono=True,
                )
                for s in settlements
            ]
            main_body.controls.append(
                ft.Container(
                    padding=10,
                    border_radius=8,
                    bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
                    content=ft.Row(
                        spacing=8,
                        wrap=True,
                        controls=[ft.Text("近期交割款：", size=12, weight=ft.FontWeight.BOLD), *s_pills],
                    ),
                )
            )

        if not positions:
            main_body.controls.append(
                empty_state(ft.Icons.INVENTORY_2_OUTLINED, "尚無持股資料", "點擊左側「同步最新資料」更新目前持股與買入明細。")
            )
            return

        total_cost = sum(p["total_cost"] for p in positions)
        total_mv = sum(p["market_value"] for p in positions)
        total_pnl = sum(p["pnl"] for p in positions)
        total_div = sum(p["total_ex_dividends"] for p in positions)
        fg_all, _, _ = pnl_style(total_pnl)
        fg_div, _, _ = pnl_style(total_pnl + total_div)

        main_body.controls.append(
            ft.Row(
                spacing=10,
                controls=[
                    kpi_box("總成本", fmt_money(total_cost), [f"共 {len(positions)} 檔"]),
                    kpi_box("總市值", fmt_money(total_mv), [f"價差 {fmt_money(total_mv - total_cost, signed=True)}"]),
                    kpi_box("未實現損益", fmt_money(total_pnl, signed=True), [fmt_pct(100 * total_pnl / total_cost if total_cost else 0)], value_color=fg_all),
                    kpi_box("含息總損益", fmt_money(total_pnl + total_div, signed=True), [f"累計除息 +{fmt_money(total_div)}"], value_color=fg_div),
                ],
            )
        )

        for p in positions:
            fg, bg, bd = pnl_style(p["pnl"])
            fg_d, bg_d, bd_d = pnl_style(p["total_return_with_div"])
            pills = [
                pill(f"{int(p['quantity']):,} 股", ft.Colors.BLUE_800, ft.Colors.BLUE_50, ft.Colors.BLUE_200, mono=True),
                pill(f"均 {p['avg_price']:g} → 現 {p['last_price']:g}", ft.Colors.GREY_800, ft.Colors.WHITE, ft.Colors.GREY_300, mono=True),
                pill(f"未實現 {fmt_money(p['pnl'], signed=True)} ({fmt_pct(p['pnl_pct'])})", fg, bg, bd, mono=True),
            ]
            if p["total_ex_dividends"]:
                pills.append(
                    pill(
                        f"除息 +{fmt_money(p['total_ex_dividends'])} · 含息 {fmt_money(p['total_return_with_div'], signed=True)} ({fmt_pct(p['return_with_div_pct'])})",
                        fg_d,
                        bg_d,
                        bd_d,
                        mono=True,
                    )
                )

            lot_controls: list[ft.Control] = []
            for d in p["lots"]:
                l_fg, _, _ = pnl_style(d["pnl"])
                lot_kind = "零股/定期" if int(d["quantity"]) < 1000 else "整張"
                lot_controls.append(
                    ft.Row(
                        spacing=10,
                        controls=[
                            ft.Text(d["buy_date"], size=11, font_family=MONO, width=88),
                            pill(lot_kind, ft.Colors.GREY_700, ft.Colors.WHITE, ft.Colors.GREY_300),
                            ft.Text(f"{int(d['quantity']):,} 股", size=11, font_family=MONO, width=78, text_align=ft.TextAlign.RIGHT),
                            ft.Text(f"成本 {fmt_money(d['cost'])}", size=11, font_family=MONO, width=105, text_align=ft.TextAlign.RIGHT),
                            ft.Text(f"損益 {fmt_money(d['pnl'], signed=True)}", size=11, font_family=MONO, width=105, color=l_fg, text_align=ft.TextAlign.RIGHT),
                            ft.Text(f"費 {fmt_money(d['fee'])}", size=11, font_family=MONO, width=68, color=ft.Colors.GREY_600),
                            ft.Text(f"息 {fmt_money(d['ex_dividends'])}", size=11, font_family=MONO, width=82, color=ft.Colors.ORANGE_800 if d["ex_dividends"] else ft.Colors.GREY_500),
                            ft.Text(f"#{d['dseq']}", size=11, font_family=MONO, color=ft.Colors.GREY_500),
                        ],
                    )
                )

            main_body.controls.append(
                ft.Container(
                    border_radius=8,
                    bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
                    border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
                    content=ft.ExpansionTile(
                        title=ft.Row(
                            spacing=8,
                            controls=[
                                ft.Text(f"{p['code']} {p['name']}", size=14, weight=ft.FontWeight.W_600),
                                ft.Text(f"共 {p['lot_count']} 筆買入", size=11, color=ft.Colors.GREY_600),
                            ],
                        ),
                        subtitle=ft.Container(padding=ft.Padding(0, 4, 0, 0), content=ft.Row(pills, wrap=True, spacing=6, run_spacing=4)),
                        controls=[
                            ft.Container(
                                padding=ft.Padding(16, 4, 16, 12),
                                content=ft.Column(spacing=4, controls=lot_controls or [ft.Text("無買入明細", size=11, color=ft.Colors.GREY_500)]),
                            )
                        ],
                    ),
                )
            )

    # ---------------- 視圖 4：DuckDB 2.0+ SQL 分析台 ----------------
    def run_sql_query(_=None):
        t0 = time.perf_counter()
        try:
            cols, rows = analytics.run_custom_sql(sql_input.value or "")
        except Exception as ex:
            sql_status.value = f"SQL 錯誤：{ex}"
            sql_status.color = ft.Colors.ERROR
            page.update()
            return
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        st["sql_cols"] = cols
        st["sql_rows"] = rows
        st["sql_ms"] = elapsed_ms

        sql_status.value = f"DuckDB {DUCKDB_VERSION} 查詢完成：{len(rows):,} 列 · 耗時 {elapsed_ms:.1f} ms"
        sql_status.color = ft.Colors.GREEN_800
        set_count(f"{len(rows):,} 列", len(rows) > 0)

        sql_result_holder.controls.clear()
        if not cols:
            sql_result_holder.controls.append(ft.Text("查詢無回傳欄位", size=12, color=ft.Colors.GREY_500))
        else:
            dt_table = ft.DataTable(
                column_spacing=18,
                heading_row_height=34,
                data_row_min_height=32,
                columns=[ft.DataColumn(ft.Text(str(c), size=12, weight=ft.FontWeight.BOLD)) for c in cols],
                rows=[
                    ft.DataRow(
                        cells=[
                            ft.DataCell(
                                ft.Text(
                                    "—" if v is None else (f"{v:,.2f}" if isinstance(v, float) and not v.is_integer() else (f"{int(v):,}" if isinstance(v, (int, float)) else str(v))),
                                    size=12,
                                    font_family=MONO if isinstance(v, (int, float)) else None,
                                )
                            )
                            for v in row
                        ]
                    )
                    for row in rows
                ],
            )
            sql_result_holder.controls.append(ft.Row([dt_table], scroll=ft.ScrollMode.AUTO))
        page.update()

    def render_sql_workbench():
        right_icon.icon = ft.Icons.TERMINAL_ROUNDED
        right_title.value = f"DuckDB {DUCKDB_VERSION} 唯讀 SQL 分析台"
        pager.visible = False
        main_body.controls.clear()

        def load_preset(sql_text: str):
            sql_input.value = sql_text
            run_sql_query()

        preset_chips = [
            ft.Chip(label=ft.Text(label, size=11), on_click=lambda _, s=sql: load_preset(s))
            for label, sql in SQL_PRESETS.values()
        ]
        run_btn = ft.FilledButton("執行 SQL", icon=ft.Icons.PLAY_ARROW_ROUNDED, on_click=run_sql_query)

        main_body.controls.extend(
            [
                ft.Text(
                    "可用資料表 / 視圖：v_realized_trades · profit_loss · profit_loss_details · positions · position_details · contracts · settlements",
                    size=11,
                    color=ft.Colors.GREY_600,
                    font_family=MONO,
                ),
                ft.Row(preset_chips, wrap=True, spacing=6, run_spacing=6),
                ft.Row([sql_input]),
                ft.Row([run_btn, sql_status], spacing=12, vertical_alignment=ft.CrossAxisAlignment.CENTER),
                sql_result_holder,
            ]
        )
        run_sql_query()

    # ---------------- 刷新畫面 ----------------
    def refresh_view(reset_page: bool = True):
        update_cache_badges()
        try:
            mode = st["mode"]
            if mode == "overview":
                render_overview()
            elif mode == "realized":
                render_realized(reset_page=reset_page)
            elif mode == "positions":
                render_positions()
            else:
                render_sql_workbench()
        except ValueError as ex:
            show_snack(str(ex), is_error=True)
        page.update()

    # ---------------- 同步作業 ----------------
    def set_busy(busy: bool, determinate: bool = False):
        st["busy"] = busy
        sync_btn.disabled = busy
        export_btn.disabled = busy
        clear_cache_btn.disabled = busy
        mode_seg.disabled = busy
        stop_btn.visible = busy
        progress_bar.visible = busy
        progress_bar.value = 0 if determinate else None
        page.update()

    def thread_progress(text: str, frac: float | None):
        def apply():
            status_text.value = text
            status_text.color = ft.Colors.GREEN_800
            if frac is not None:
                progress_bar.value = max(0.0, min(1.0, frac))
            page.update()

        loop.call_soon_threadsafe(apply)

    async def on_sync(_=None):
        if st["busy"]:
            return
        try:
            s_date = parse_iso_date(start_tf)
            e_date = parse_iso_date(end_tf)
            if not s_date or not e_date:
                raise ValueError("請填寫同步的起始與結束日期（YYYY-MM-DD）")
        except ValueError as ex:
            show_snack(str(ex), is_error=True)
            return

        set_busy(True, determinate=True)
        status_text.value = "準備同步…"
        status_text.color = ft.Colors.GREEN_800
        page.update()

        try:
            report: SyncReport = await asyncio.to_thread(
                sync_client.sync,
                storage,
                s_date,
                e_date,
                fetch_details=bool(cb_details.value),
                force=bool(cb_force.value),
                include_positions=bool(cb_positions.value),
                progress_cb=thread_progress,
            )
            if report.cancelled:
                status_text.value = "已中止同步（已完成的部分已寫入 SQLite）"
                status_text.color = ft.Colors.ORANGE_800
            elif report.chunks_skipped_cache and report.api_calls == 0:
                status_text.value = "快取命中：此區間已全部保存於 SQLite（0 次 API 呼叫）"
                status_text.color = ft.Colors.GREEN_800
            else:
                msg = (
                    f"同步完成！已實現 {report.profit_loss_synced} 筆（新抓明細 {report.details_fetched} / "
                    f"快取略過 {report.details_skipped_cache}）、持股 {report.positions_synced} 檔、"
                    f"共 {report.api_calls} 次 API 呼叫"
                )
                status_text.value = msg
                status_text.color = ft.Colors.GREEN_800
                show_snack("資料已同步並快取至 SQLite")
            cb_force.value = False
        except Exception as ex:
            status_text.value = f"同步失敗：{ex}"
            status_text.color = ft.Colors.ERROR
            show_snack(str(ex), is_error=True)

        set_busy(False)
        refresh_view(reset_page=True)

    sync_btn.on_click = lambda _: page.run_task(on_sync)

    # ---------------- 匯出 CSV ----------------
    async def on_export(_):
        if st["busy"]:
            return
        stamp = dt.datetime.now().strftime("%Y%m%d_%H%M")
        mode = st["mode"]
        fields: list[str]
        rows_out: list[dict[str, Any]]

        if mode == "sql":
            if not st["sql_cols"] or not st["sql_rows"]:
                show_snack("目前沒有可匯出的 SQL 結果", is_error=True)
                return
            fields = [str(c) for c in st["sql_cols"]]
            rows_out = [dict(zip(fields, r)) for r in st["sql_rows"]]
            default_name = f"dahow_sql_{stamp}.csv"
        elif mode == "positions":
            positions = st["positions"]
            if not positions:
                show_snack("目前沒有持股資料可匯出", is_error=True)
                return
            fields = [
                "code", "name", "buy_date", "quantity", "cost", "market_value",
                "pnl", "fee", "ex_dividends", "dseq", "cond",
            ]
            rows_out = []
            for p in positions:
                for d in p["lots"]:
                    rows_out.append({"name": p["name"], **d})
            default_name = f"dahow_positions_{stamp}.csv"
        else:
            s, e, kw, pf, sb = current_filters()
            trades = analytics.get_realized_trades(s, e, kw, pf, sb)
            if not trades:
                show_snack("目前沒有已實現交易紀錄可匯出", is_error=True)
                return
            fields = [
                "date", "code", "name", "quantity", "sell_price", "sell_amount",
                "buy_cost", "pnl", "pr_ratio", "first_buy_date", "holding_days",
                "total_fee", "total_tax", "ex_dividend_amt", "cond", "dseq",
            ]
            rows_out = trades
            default_name = f"dahow_realized_{stamp}.csv"

        path = await file_picker.save_file(dialog_title="匯出 CSV", file_name=default_name, allowed_extensions=["csv"])
        if not path:
            return
        if not path.lower().endswith(".csv"):
            path += ".csv"
        try:
            with open(path, "w", newline="", encoding="utf-8-sig") as f:
                writer = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
                writer.writeheader()
                writer.writerows(rows_out)
            show_snack(f"已匯出 {len(rows_out):,} 筆至 {path}")
        except OSError as ex:
            show_snack(f"匯出失敗：{ex}", is_error=True)

    export_btn.on_click = on_export

    # ---------------- 事件綁定 ----------------
    def on_mode_change(e):
        raw = e.data if e.data is not None else e.control.selected
        if isinstance(raw, str):
            try:
                raw = json.loads(raw)
            except ValueError:
                raw = [raw]
        vals = list(raw) if isinstance(raw, (list, tuple, set)) else ([str(raw)] if raw else [])
        if not vals:
            vals = list(e.control.selected or mode_seg.selected)
        mode = vals[0]
        mode_seg.selected = [mode]
        st["mode"] = mode
        filter_card.visible = mode != "sql"
        pnl_dd.visible = mode in ("overview", "realized")
        sort_dd.visible = mode == "realized"
        refresh_view(reset_page=True)

    mode_seg.on_change = on_mode_change

    def on_reset_filter(_):
        kw_tf.value = ""
        pnl_dd.value = "all"
        sort_dd.value = "date_desc"
        refresh_view(reset_page=True)

    apply_filter_btn.on_click = lambda _: refresh_view(reset_page=True)
    reset_filter_btn.on_click = on_reset_filter
    kw_tf.on_submit = lambda _: refresh_view(reset_page=True)
    pnl_dd.on_select = lambda _: refresh_view(reset_page=True)
    sort_dd.on_select = lambda _: refresh_view(reset_page=True)

    def go_page(delta: int):
        st["realized_page"] += delta
        render_realized(reset_page=False)
        page.update()

    prev_btn.on_click = lambda _: go_page(-1)
    next_btn.on_click = lambda _: go_page(1)

    # ================= 整體版面 =================
    left = ft.Column(
        width=390,
        spacing=12,
        scroll=ft.ScrollMode.ADAPTIVE,
        controls=[
            ft.Row([mode_seg]),
            sync_card,
            filter_card,
        ],
    )

    right_head = ft.Row(
        alignment=ft.MainAxisAlignment.SPACE_BETWEEN,
        controls=[
            ft.Row(spacing=8, controls=[right_icon, right_title, count_badge]),
            export_btn,
        ],
    )
    right_card = ft.Card(
        elevation=0,
        expand=True,
        shape=ft.RoundedRectangleBorder(radius=12),
        content=ft.Container(
            padding=16,
            border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
            border_radius=12,
            content=ft.Column(spacing=12, expand=True, controls=[right_head, main_body, pager]),
        ),
    )

    page.add(
        header,
        ft.Row(
            expand=True,
            spacing=16,
            vertical_alignment=ft.CrossAxisAlignment.START,
            controls=[left, ft.Column([right_card], expand=True)],
        ),
    )

    # 啟動即從 SQLite 離線載入（不自動觸發 API 呼叫）
    sort_dd.visible = False
    refresh_view(reset_page=True)


if __name__ == "__main__":
    ft.run(main)
