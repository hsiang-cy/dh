"""永豐金證券唯讀分析桌面工具（Flet 1.1.4 + Shioaji 1.8.1 + SQLite 快取 + DuckDB 2.0+ 分析引擎）。"""

from __future__ import annotations

import asyncio
import datetime as dt
import sqlite3
import time
from pathlib import Path
from typing import Any

import duckdb
import flet as ft
import shioaji as sj

from analytics import DUCKDB_VERSION, SQL_PRESETS, AnalyticsEngine, ReadOnlySqlError
from shioaji_client import (
    ShioajiStreamManager,
    ShioajiSyncClient,
    StreamError,
    SyncError,
    SyncOptions,
    SyncReport,
)
from storage import Storage, taipei_now, taipei_today
from ui.common import (
    BLUE_STYLE,
    DAILY_SORT_OPTIONS,
    GREEN,
    GREEN_STYLE,
    MONO,
    NEUTRAL_STYLE,
    PAGE_SIZE,
    PNL_FILTERS,
    PROFIT_STYLE,
    QUOTA_WARN_RATIO,
    SCANNER_LABELS,
    SORT_OPTIONS,
    InvalidDateInputError,
    card,
    dropdown,
    empty_state,
    make_pill_badge,
    market_session_label,
    parse_iso_date,
    write_csv,
    write_json,
)
from ui.tabs_market import (
    build_bidask_ladder_card,
    build_index_structure_controls,
    build_inspector_card,
    build_kbar_table_card,
    build_scanner_and_daily_controls,
    build_signals_wall_card,
    build_ticks_card,
    build_watchlist_table,
)
from ui.tabs_portfolio import (
    build_overview_controls,
    build_positions_controls,
    build_profit_loss_summary_card,
    build_realized_tile,
)
from ui.tabs_risk_sql import (
    build_risk_and_credit_controls,
    build_sql_result_table,
    build_sql_schema_strip,
)

NAV_TABS: tuple[tuple[str, str, ft.IconData], ...] = (
    ("overview", "總覽分析", ft.Icons.INSIGHTS_ROUNDED),
    ("positions", "目前持股", ft.Icons.PIE_CHART_ROUNDED),
    ("realized", "已實現損益", ft.Icons.RECEIPT_LONG_ROUNDED),
    ("watchlist", "自選與即時看盤", ft.Icons.STAR_ROUNDED),
    ("charts", "K 線與個股健檢", ft.Icons.CANDLESTICK_CHART_ROUNDED),
    ("radar", "大盤結構與雷達", ft.Icons.RADAR_ROUNDED),
    ("risk", "風控監理與籌碼", ft.Icons.SHIELD_ROUNDED),
    ("sql", "DuckDB SQL 工作台", ft.Icons.TERMINAL_ROUNDED),
)

_OPERATIONAL_ERRORS = (SyncError, StreamError, sj.ShioajiError, sqlite3.Error, OSError, ValueError, RuntimeError)


class DahowApp:
    """永豐金交易歷史與市場行情分析桌面應用程式控制器（全站嚴格唯讀、全面不含勝率）。"""

    def __init__(self, page: ft.Page) -> None:
        """初始化頁面設定、資料服務、串流管理員與介面控制項。"""
        self.page = page
        self._configure_page()

        self.storage = Storage()
        self.analytics = AnalyticsEngine(self.storage.db_path)
        self.sync_client = ShioajiSyncClient()
        self.stream_mgr = ShioajiStreamManager(self.storage)

        self.file_picker = ft.FilePicker()
        self.page.services.append(self.file_picker)
        self.loop = asyncio.get_running_loop()

        self.mode = "overview"
        self.busy = False
        self.realized_rows: list[dict[str, Any]] = []
        self.realized_page = 0
        self.positions: list[dict[str, Any]] = []
        self.settlements: list[dict[str, Any]] = []
        self.sql_cols: list[str] = []
        self.sql_rows: list[tuple[Any, ...]] = []
        self.sql_ms = 0.0

        # 自選股 / K線 / 雷達互動狀態
        watchlists = self.storage.list_watchlists()
        self.active_watchlist_id = watchlists[0]["id"] if watchlists else 0
        self.live_ticks: dict[str, dict[str, Any]] = {}
        self.live_bidasks: dict[str, dict[str, Any]] = {}
        self.live_signals: list[dict[str, Any]] = []
        self.live_halt_text = ""

        self.chart_code = "2330"
        self.chart_region = "TW"
        self.chart_sec_type = "STK"
        self.chart_interval = "15m"
        self.chart_ticks: list[dict[str, Any]] = []

        self.radar_submode = "structure"  # structure | signals | rankings
        self.radar_index = "IX0001"
        self.radar_scanner_type = "AmountRank"
        self.radar_daily_sort = "amount_desc"
        self.radar_min_amount_m = 0.0

        self._init_header_and_nav_controls()
        self._init_sync_and_filter_controls()
        self._init_tab_controls()
        self.page.on_disconnect = self._on_disconnect

    def _configure_page(self) -> None:
        self.page.title = "永豐金交易歷史與市場分析工具（唯讀）"
        self.page.window.width = 1420
        self.page.window.height = 900
        self.page.window.min_width = 1100
        self.page.window.min_height = 720
        self.page.padding = 18
        self.page.theme_mode = ft.ThemeMode.LIGHT
        self.page.theme = ft.Theme(color_scheme_seed=ft.Colors.GREEN, use_material3=True)

    def _init_header_and_nav_controls(self) -> None:
        self.readonly_pill = make_pill_badge("唯讀安全模式", GREEN_STYLE, icon=ft.Icons.VERIFIED_USER_OUTLINED)
        self.session_pill = make_pill_badge("台股盤後", NEUTRAL_STYLE, icon=ft.Icons.SCHEDULE_ROUNDED)
        self.balance_pill = make_pill_badge(
            "餘額 —",
            NEUTRAL_STYLE,
            icon=ft.Icons.ACCOUNT_BALANCE_WALLET_OUTLINED,
            mono=True,
        )
        self.usage_pill = make_pill_badge("流量 — / 500 MB", BLUE_STYLE, icon=ft.Icons.DATA_USAGE_ROUNDED, mono=True)
        self.cache_pill = make_pill_badge("SQLite 0 筆", GREEN_STYLE, icon=ft.Icons.STORAGE_ROUNDED)
        self.duckdb_pill = make_pill_badge(
            f"DuckDB {DUCKDB_VERSION}",
            BLUE_STYLE,
            icon=ft.Icons.ANALYTICS_OUTLINED,
            mono=True,
        )

        self.nav_buttons: dict[str, ft.Button] = {}
        self.nav_holder = ft.Column(spacing=4)

        self.right_title = ft.Text("總覽分析", size=15, weight=ft.FontWeight.BOLD)
        self.right_icon = ft.Icon(ft.Icons.INSIGHTS_ROUNDED, size=20, color=GREEN)
        self.count_badge = make_pill_badge("0 筆", NEUTRAL_STYLE)
        self.export_csv_btn = ft.FilledTonalButton(
            "匯出 CSV",
            icon=ft.Icons.DOWNLOAD_ROUNDED,
            on_click=self._on_export_csv,
        )
        self.export_json_btn = ft.OutlinedButton(
            "匯出 JSON",
            icon=ft.Icons.DATA_OBJECT_ROUNDED,
            visible=False,
            on_click=self._on_export_json,
        )
        self.main_body = ft.Column(spacing=12, expand=True, scroll=ft.ScrollMode.ADAPTIVE)
        self.page_text = ft.Text("", size=12, color=ft.Colors.GREY_600)
        self.prev_btn = ft.IconButton(
            icon=ft.Icons.CHEVRON_LEFT_ROUNDED,
            tooltip="上一頁",
            disabled=True,
            on_click=lambda _: self._go_page(-1),
        )
        self.next_btn = ft.IconButton(
            icon=ft.Icons.CHEVRON_RIGHT_ROUNDED,
            tooltip="下一頁",
            disabled=True,
            on_click=lambda _: self._go_page(1),
        )
        self.pager = ft.Row(
            [self.prev_btn, self.page_text, self.next_btn],
            alignment=ft.MainAxisAlignment.CENTER,
            visible=False,
        )

    def _init_sync_and_filter_controls(self) -> None:
        today = taipei_today()
        default_start = (today - dt.timedelta(days=365)).isoformat()
        default_end = today.isoformat()

        self.start_tf = ft.TextField(
            label="起始日期",
            value=default_start,
            expand=True,
            text_style=ft.TextStyle(font_family=MONO, size=12),
        )
        self.end_tf = ft.TextField(
            label="結束日期",
            value=default_end,
            expand=True,
            text_style=ft.TextStyle(font_family=MONO, size=12),
        )
        self.cb_details = ft.Checkbox(label="同步逐筆買入明細（手續費/稅/持有天數）", value=True)
        self.cb_positions = ft.Checkbox(label="同步持股、買入明細、交割款與盤中額度", value=True)
        self.cb_regulatory = ft.Checkbox(label="同步全市場處置股與注意股", value=True)
        self.cb_index_comp = ft.Checkbox(label="同步大盤 IX0001/IX0043 32 產業結構", value=True)
        self.cb_force = ft.Checkbox(label="強制重抓（忽略已快取日期區間）", value=False)
        self.progress_bar = ft.ProgressBar(value=0, visible=False, color=GREEN)
        self.status_text = ft.Text("已從 SQLite 本地快取離線載入", size=12, color=ft.Colors.GREY_600)
        self.cache_info_text = ft.Text("", size=11, color=ft.Colors.GREY_500)
        self.stop_btn = ft.OutlinedButton(
            "停止",
            icon=ft.Icons.STOP_ROUNDED,
            visible=False,
            on_click=lambda _: self.sync_client.cancel_event.set(),
        )
        self.sync_btn = ft.FilledButton(
            content=ft.Row(
                alignment=ft.MainAxisAlignment.CENTER,
                spacing=8,
                controls=[
                    ft.Icon(ft.Icons.SYNC_ROUNDED, size=20),
                    ft.Text("同步最新資料", size=14, weight=ft.FontWeight.BOLD),
                ],
            ),
            height=42,
            expand=True,
            on_click=lambda _: self.page.run_task(self._on_sync),
        )
        self.clear_cache_btn = ft.TextButton(
            "清空快取",
            icon=ft.Icons.DELETE_SWEEP_OUTLINED,
            on_click=self._confirm_clear_cache,
        )

        self.kw_tf = ft.TextField(
            label="標的代碼或名稱",
            hint_text="例如 0050、2330、台積電",
            prefix_icon=ft.Icons.SEARCH_ROUNDED,
            on_submit=lambda _: self._refresh_view(reset_page=True),
        )
        self.pnl_dd = dropdown(
            "損益方向",
            PNL_FILTERS,
            "all",
            expand=True,
            on_select=lambda _: self._refresh_view(reset_page=True),
        )
        self.sort_dd = dropdown(
            "排序方式",
            SORT_OPTIONS,
            "date_desc",
            expand=True,
            on_select=lambda _: self._refresh_view(reset_page=True),
        )
        self.apply_filter_btn = ft.FilledTonalButton(
            "套用篩選",
            icon=ft.Icons.FILTER_LIST_ROUNDED,
            expand=True,
            on_click=lambda _: self._refresh_view(reset_page=True),
        )
        self.reset_filter_btn = ft.TextButton("重設", on_click=self._on_reset_filter)
        self.filter_card = self._build_filter_card()

    def _init_tab_controls(self) -> None:
        # 頁籤 4：自選與即時看盤
        self.wl_code_tf = ft.TextField(label="代碼", hint_text="2330 / AAPL / NDX", width=130)
        self.wl_region_dd = dropdown("市場", {"TW": "台股 TW", "US": "美股 US"}, "TW")
        self.wl_sec_dd = dropdown("類型", {"STK": "股票 STK", "IND": "指數 IND"}, "STK")
        self.wl_note_tf = ft.TextField(label="備註（選填）", width=120)
        self.wl_group_tf = ft.TextField(label="新增群組名稱", hint_text="例：AI 概念股", width=150)
        self.wl_odd_cb = ft.Checkbox(label="盤中零股串流", value=False)

        # 頁籤 5：K 線與個股健檢
        self.chart_code_tf = ft.TextField(label="標的代碼", value=self.chart_code, width=120)
        self.chart_region_dd = dropdown("市場", {"TW": "台股 TW", "US": "美股 US"}, self.chart_region)
        self.chart_sec_dd = dropdown("類型", {"STK": "股票", "IND": "指數"}, self.chart_sec_type)
        self.chart_interval_dd = dropdown(
            "週期",
            {"1m": "1 分", "5m": "5 分", "15m": "15 分", "60m": "60 分", "1D": "日線 1D"},
            self.chart_interval,
            on_select=self._on_chart_interval_change,
        )

        # 頁籤 6：大盤雷達
        self.radar_scanner_dd = dropdown(
            "排行榜類型",
            SCANNER_LABELS,
            self.radar_scanner_type,
            on_select=self._on_radar_scanner_change,
        )
        self.radar_daily_sort_dd = dropdown(
            "全市場排序",
            DAILY_SORT_OPTIONS,
            self.radar_daily_sort,
            on_select=self._on_radar_daily_sort_change,
        )
        self.radar_min_amt_tf = ft.TextField(
            label="最低成交額(百萬)",
            value="0",
            width=130,
            on_submit=self._on_radar_min_amt_submit,
        )

        # 頁籤 8：DuckDB SQL 工作台
        self.sql_input = ft.TextField(
            multiline=True,
            min_lines=5,
            max_lines=10,
            expand=True,
            value=SQL_PRESETS["monthly_pnl"][1],
            text_style=ft.TextStyle(font_family=MONO, size=12),
            hint_text="輸入唯讀 DuckDB SQL（封鎖寫入類 DML/DDL 語句）",
        )
        self.sql_status = ft.Text("", size=12, color=ft.Colors.GREY_600)
        self.sql_result_holder = ft.Column(spacing=8)

    def mount(self) -> None:
        """組裝完整版面並從 SQLite 離線載入初始視圖。"""
        self._rebuild_nav_buttons()
        left = ft.Column(
            width=360,
            spacing=12,
            scroll=ft.ScrollMode.ADAPTIVE,
            controls=[
                card(ft.Icons.MENU_ROUNDED, "功能導覽（8 大模組）", self.nav_holder),
                self._build_sync_card(),
                self.filter_card,
            ],
        )
        self.page.add(
            self._build_header(),
            ft.Row(
                expand=True,
                spacing=16,
                vertical_alignment=ft.CrossAxisAlignment.START,
                controls=[left, ft.Column([self._build_right_card()], expand=True)],
            ),
        )
        self.sort_dd.visible = False
        self._refresh_view(reset_page=True)

    def _on_disconnect(self, _e: object) -> None:
        self.stream_mgr.stop()

    # ---------------- 版面元件 ----------------
    def _rebuild_nav_buttons(self) -> None:
        self.nav_holder.controls.clear()
        for key, label, icon in NAV_TABS:
            active = self.mode == key
            btn = ft.Container(
                border_radius=8,
                padding=ft.Padding(12, 8, 12, 8),
                bgcolor=ft.Colors.GREEN_50 if active else ft.Colors.TRANSPARENT,
                border=ft.Border.all(1, ft.Colors.GREEN_300 if active else ft.Colors.TRANSPARENT),
                on_click=lambda _, k=key: self._switch_mode(k),
                content=ft.Row(
                    spacing=10,
                    controls=[
                        ft.Icon(icon, size=18, color=GREEN if active else ft.Colors.GREY_700),
                        ft.Text(
                            label,
                            size=13,
                            weight=ft.FontWeight.BOLD if active else ft.FontWeight.W_500,
                            color=ft.Colors.GREEN_900 if active else ft.Colors.ON_SURFACE,
                        ),
                    ],
                ),
            )
            self.nav_holder.controls.append(btn)

    def _build_header(self) -> ft.Row:
        return ft.Row(
            alignment=ft.MainAxisAlignment.SPACE_BETWEEN,
            vertical_alignment=ft.CrossAxisAlignment.CENTER,
            wrap=True,
            run_spacing=8,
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
                                ft.Text("永豐金交易歷史與市場分析工具", size=19, weight=ft.FontWeight.BOLD),
                                ft.Text(
                                    "Shioaji 1.8.1 唯讀同步 · SQLite 增量快取 · DuckDB 2.0+ 分析 · 零流量即時推播",
                                    size=11,
                                    color=ft.Colors.GREY_600,
                                ),
                            ],
                        ),
                    ],
                ),
                ft.Row(
                    spacing=6,
                    wrap=True,
                    controls=[
                        self.readonly_pill.container,
                        self.session_pill.container,
                        self.balance_pill.container,
                        self.usage_pill.container,
                        self.cache_pill.container,
                        self.duckdb_pill.container,
                    ],
                ),
            ],
        )

    def _build_sync_card(self) -> ft.Card:
        preset_row = ft.Row(
            wrap=True,
            spacing=6,
            run_spacing=6,
            controls=[
                ft.Chip(label=ft.Text("近 3 個月", size=11), on_click=lambda _: self._apply_date_preset(90)),
                ft.Chip(label=ft.Text("今年以來", size=11), on_click=lambda _: self._apply_date_preset(None, ytd=True)),
                ft.Chip(label=ft.Text("近 1 年", size=11), on_click=lambda _: self._apply_date_preset(365)),
                ft.Chip(label=ft.Text("近 3 年", size=11), on_click=lambda _: self._apply_date_preset(365 * 3)),
            ],
        )
        return card(
            ft.Icons.CLOUD_SYNC_ROUNDED,
            "資料同步（SQLite 快取）",
            ft.Column(
                spacing=8,
                controls=[
                    ft.Row([self.start_tf, ft.Text("～"), self.end_tf], spacing=6),
                    preset_row,
                    self.cb_details,
                    self.cb_positions,
                    self.cb_regulatory,
                    self.cb_index_comp,
                    self.cb_force,
                    ft.Row([self.sync_btn, self.stop_btn], spacing=8),
                    self.progress_bar,
                    self.status_text,
                    ft.Divider(height=1),
                    self.cache_info_text,
                ],
            ),
            trailing=self.clear_cache_btn,
        )

    def _build_filter_card(self) -> ft.Card:
        return card(
            ft.Icons.TUNE_ROUNDED,
            "檢視篩選",
            ft.Column(
                spacing=10,
                controls=[
                    self.kw_tf,
                    self.pnl_dd,
                    self.sort_dd,
                    ft.Row([self.apply_filter_btn, self.reset_filter_btn], spacing=8),
                ],
            ),
        )

    def _build_right_card(self) -> ft.Card:
        right_head = ft.Row(
            alignment=ft.MainAxisAlignment.SPACE_BETWEEN,
            controls=[
                ft.Row(spacing=8, controls=[self.right_icon, self.right_title, self.count_badge.container]),
                ft.Row(spacing=8, controls=[self.export_json_btn, self.export_csv_btn]),
            ],
        )
        return ft.Card(
            elevation=0,
            expand=True,
            shape=ft.RoundedRectangleBorder(radius=12),
            content=ft.Container(
                padding=16,
                border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
                border_radius=12,
                content=ft.Column(spacing=12, expand=True, controls=[right_head, self.main_body, self.pager]),
            ),
        )

    # ---------------- 狀態列與共通工具 ----------------
    def _show_snack(self, message: str, *, is_error: bool = False) -> None:
        snack = ft.SnackBar(
            content=ft.Text(message),
            bgcolor=ft.Colors.ERROR if is_error else ft.Colors.GREEN_800,
        )
        self.page.overlay.append(snack)
        snack.open = True
        self.page.update()

    def _update_header_badges(self) -> None:
        sess_txt, sess_colors = market_session_label()
        self.session_pill.set_text(sess_txt)
        self.session_pill.set_colors(sess_colors)

        stats = self.storage.get_cache_stats()
        pl_cnt = stats["profit_loss_count"]
        pld_cnt = stats["profit_loss_detail_count"]
        pos_cnt = stats["positions_count"]
        self.cache_pill.set_text(f"SQLite {pl_cnt} 筆 / 持股 {pos_cnt}")

        bal = stats["last_balance"]
        self.balance_pill.set_text(f"餘額 ${float(bal):,.0f}" if bal else "餘額 —")

        used_s = stats["last_usage_mb"]
        limit_s = stats["last_usage_limit_mb"]
        conns_s = stats["last_usage_connections"]
        if used_s and limit_s:
            used_val = float(used_s)
            limit_val = float(limit_s) or 500.0
            conn_suffix = f" ({conns_s}連線)" if conns_s else ""
            self.usage_pill.set_text(f"流量 {used_val:.1f}/{limit_val:.0f} MB{conn_suffix}")
            self.usage_pill.set_colors(PROFIT_STYLE if (used_val / limit_val) >= QUOTA_WARN_RATIO else BLUE_STYLE)
        else:
            self.usage_pill.set_text("流量 — / 500 MB")

        parts = [
            f"快取：{pl_cnt} 筆已實現（{pld_cnt} 含明細）、{pos_cnt} 持股、{stats['snapshots_count']} 快照",
            (
                f"監理：處置 {stats['punish_count']} / 注意 {stats['notice_count']} · "
                f"大盤成分 {stats['index_components_count']} · 日行情 {stats['daily_quotes_count']}"
            ),
        ]
        if stats["min_date"] and stats["max_date"]:
            parts.append(f"已實現涵蓋：{stats['min_date']} ~ {stats['max_date']}")
        if stats["last_sync_at"]:
            parts.append(f"上次同步：{stats['last_sync_at']}")
        self.cache_info_text.value = "\n".join(parts)

    def _current_filters(self) -> tuple[str, str, str, str, str]:
        s = parse_iso_date(self.start_tf)
        e = parse_iso_date(self.end_tf)
        pnl_val = self.pnl_dd.value if isinstance(self.pnl_dd.value, str) and self.pnl_dd.value else "all"
        sort_val = self.sort_dd.value if isinstance(self.sort_dd.value, str) and self.sort_dd.value else "date_desc"
        return s, e, (self.kw_tf.value or "").strip(), pnl_val, sort_val

    def _apply_date_preset(self, days: int | None, *, ytd: bool = False) -> None:
        end_d = taipei_today()
        start_d = dt.date(end_d.year, 1, 1) if ytd else end_d - dt.timedelta(days=days or 365)
        self.start_tf.value = start_d.isoformat()
        self.end_tf.value = end_d.isoformat()
        self._refresh_view()

    def _switch_mode(self, mode: str) -> None:
        if self.busy:
            return
        self.mode = mode
        self._rebuild_nav_buttons()
        self.filter_card.visible = mode in ("overview", "positions", "realized", "risk", "radar")
        self.pnl_dd.visible = mode in ("overview", "realized")
        self.sort_dd.visible = mode == "realized"
        self.export_json_btn.visible = mode == "sql"
        self._refresh_view(reset_page=True)

    def _confirm_clear_cache(self, _e: object) -> None:
        def close_dialog(_ev: object) -> None:
            dlg.open = False
            self.page.update()

        def do_clear(_ev: object) -> None:
            dlg.open = False
            self.storage.clear_all_cache()
            self._refresh_view()
            self._show_snack("已清空 SQLite 快取（保留自選股清單）")

        dlg = ft.AlertDialog(
            title=ft.Text("清空本地快取？", weight=ft.FontWeight.BOLD),
            content=ft.Text("這只會清除本地 SQLite 同步快取（保留自選股，且不會影響券商帳戶）。", size=13),
            actions=[
                ft.TextButton("取消", on_click=close_dialog),
                ft.FilledButton("確認清空", on_click=do_clear),
            ],
        )
        self.page.overlay.append(dlg)
        dlg.open = True
        self.page.update()

    # ---------------- 8 大頁籤渲染 ----------------
    def _refresh_view(self, *, reset_page: bool = True) -> None:
        self._update_header_badges()
        renderers = {
            "overview": self._render_overview,
            "positions": self._render_positions,
            "realized": lambda: self._render_realized(reset_page=reset_page),
            "watchlist": self._render_watchlist,
            "charts": self._render_charts,
            "radar": self._render_radar,
            "risk": self._render_risk,
            "sql": self._render_sql_workbench,
        }
        try:
            renderers[self.mode]()
        except ValueError as ex:
            self._show_snack(str(ex), is_error=True)
        self.page.update()

    def _render_overview(self) -> None:
        s, e, kw, pf, _ = self._current_filters()
        kpis = self.analytics.get_overview_kpis(s, e, kw, pf)
        monthly = self.analytics.get_monthly_pnl(s, e, kw, pf)
        ranking = self.analytics.get_symbol_ranking(s, e, kw, pf)
        _, settlements = self.analytics.get_positions_with_details()
        extras: dict[str, Any] = {
            "settlements": settlements,
            "trading_limits": self.analytics.get_latest_trading_limits(),
            "risk_rows": self.analytics.get_portfolio_risk_radar(),
        }
        self.right_icon.icon = ft.Icons.INSIGHTS_ROUNDED
        self.right_title.value = "總覽分析（DuckDB 2.0+）"
        self.count_badge.set_active_style(f"{kpis['trade_count']} 筆已實現", active=kpis["trade_count"] > 0)
        self.pager.visible = False
        self.main_body.controls = build_overview_controls(
            kpis,
            monthly,
            ranking,
            meta=self.storage.get_meta(),
            extras=extras,
        )

    def _render_positions(self) -> None:
        _, _, kw, _, _ = self._current_filters()
        positions, settlements = self.analytics.get_positions_with_details(kw)
        dca_rows = self.analytics.get_dca_vs_lot_comparison(kw)
        self.positions = positions
        self.settlements = settlements

        self.right_icon.icon = ft.Icons.PIE_CHART_ROUNDED
        self.right_title.value = "目前持股、逐筆買入與零股/整張比較"
        self.count_badge.set_active_style(f"{len(positions)} 檔持股", active=len(positions) > 0)
        self.pager.visible = False
        self.main_body.controls = build_positions_controls(positions, settlements, dca_rows)

    def _render_realized(self, *, reset_page: bool = False) -> None:
        if reset_page:
            s, e, kw, pf, sb = self._current_filters()
            self.realized_rows = self.analytics.get_realized_trades(s, e, kw, pf, sb)
            self.realized_page = 0

        rows = self.realized_rows
        self.right_icon.icon = ft.Icons.RECEIPT_LONG_ROUNDED
        self.right_title.value = "已實現交易明細與官方彙總對帳"
        self.count_badge.set_active_style(f"{len(rows):,} 筆", active=len(rows) > 0)
        self.main_body.controls.clear()

        if not rows:
            self.pager.visible = False
            self.main_body.controls.append(
                empty_state(
                    ft.Icons.SEARCH_OFF_ROUNDED,
                    "找不到符合條件的已實現交易",
                    "請調整日期/篩選條件，或點擊左側同步最新資料。",
                )
            )
        else:
            total_pages = max(1, -(-len(rows) // PAGE_SIZE))
            p = max(0, min(self.realized_page, total_pages - 1))
            self.realized_page = p
            chunk = rows[p * PAGE_SIZE : (p + 1) * PAGE_SIZE]
            details_by_pl = self.analytics.get_realized_trade_details_batch([int(r["id"]) for r in chunk])
            for r in chunk:
                self.main_body.controls.append(build_realized_tile(r, details_by_pl.get(int(r["id"]), [])))
            self.page_text.value = f"第 {p + 1} / {total_pages} 頁（共 {len(rows):,} 筆）"
            self.prev_btn.disabled = p <= 0
            self.next_btn.disabled = p + 1 >= total_pages
            self.pager.visible = total_pages > 1

        _, _, kw, _, _ = self._current_filters()
        summaries = self.analytics.get_profit_loss_summaries(kw)
        if summaries:
            self.main_body.controls.append(build_profit_loss_summary_card(summaries))

    def _render_watchlist(self) -> None:
        watchlists = self.storage.list_watchlists()
        if watchlists and not any(w["id"] == self.active_watchlist_id for w in watchlists):
            self.active_watchlist_id = watchlists[0]["id"]
        quotes = self.analytics.get_watchlist_quotes(self.active_watchlist_id) if self.active_watchlist_id else []

        self.right_icon.icon = ft.Icons.STAR_ROUNDED
        self.right_title.value = "自選股與零流量即時看盤（台股 / 美股 / 指數）"
        self.count_badge.set_active_style(
            f"{len(quotes)} 檔 · 串流 {self.stream_mgr.topic_count}/200",
            active=self.stream_mgr.is_running or len(quotes) > 0,
        )
        self.pager.visible = False

        group_chips: list[ft.Control] = [
            ft.Chip(
                label=ft.Text(f"{w['name']} ({w['item_count']})", size=11),
                selected=w["id"] == self.active_watchlist_id,
                on_click=lambda _, wid=w["id"]: self._select_watchlist(wid),
            )
            for w in watchlists
        ]
        stream_active = self.stream_mgr.is_running
        stream_btn = ft.FilledButton(
            "停止即時串流" if stream_active else "啟動零流量即時串流",
            icon=ft.Icons.STOP_CIRCLE_OUTLINED if stream_active else ft.Icons.SENSORS_ROUNDED,
            on_click=lambda _: self.page.run_task(self._toggle_watchlist_stream),
        )
        snap_btn = ft.FilledTonalButton(
            "更新快照",
            icon=ft.Icons.REFRESH_ROUNDED,
            on_click=lambda _: self.page.run_task(self._refresh_watchlist_snapshots),
        )

        toolbar = card(
            ft.Icons.PLAYLIST_ADD_ROUNDED,
            "本地自選群組管理與即時看盤控制（SQLite）",
            ft.Column(
                spacing=10,
                controls=[
                    ft.Row(
                        wrap=True,
                        spacing=6,
                        run_spacing=6,
                        vertical_alignment=ft.CrossAxisAlignment.CENTER,
                        controls=[
                            *group_chips,
                            self.wl_group_tf,
                            ft.OutlinedButton("新增群組", on_click=self._on_create_watchlist),
                        ],
                    ),
                    ft.Row(
                        wrap=True,
                        spacing=8,
                        run_spacing=8,
                        vertical_alignment=ft.CrossAxisAlignment.CENTER,
                        controls=[
                            self.wl_region_dd,
                            self.wl_sec_dd,
                            self.wl_code_tf,
                            self.wl_note_tf,
                            ft.FilledTonalButton("加入標的", icon=ft.Icons.ADD_ROUNDED, on_click=self._on_add_wl_item),
                            snap_btn,
                            stream_btn,
                            self.wl_odd_cb,
                        ],
                    ),
                    *(
                        [ft.Text(f"美股暫停狀態：{self.live_halt_text}", size=11, color=ft.Colors.ORANGE_800)]
                        if self.live_halt_text
                        else []
                    ),
                ],
            ),
        )

        self.main_body.controls = [
            toolbar,
            build_watchlist_table(
                quotes,
                self.live_ticks,
                on_inspect=self._jump_to_inspector,
                on_remove=self._on_remove_wl_item,
            ),
            build_bidask_ladder_card(self.live_bidasks),
        ]

    def _render_charts(self) -> None:
        self.right_icon.icon = ft.Icons.CANDLESTICK_CHART_ROUNDED
        self.right_title.value = f"K 線多週期重採樣與個股健檢（{self.chart_region}/{self.chart_code}）"
        self.pager.visible = False

        bars = self.analytics.get_resampled_kbars(
            self.chart_code,
            region=self.chart_region,
            interval=self.chart_interval,
        )
        info = self.analytics.get_contract_inspector(
            self.chart_code,
            region=self.chart_region,
            security_type=self.chart_sec_type,
        )
        self.count_badge.set_active_style(f"{len(bars)} 根 {self.chart_interval} K棒", active=len(bars) > 0)

        controls_bar = card(
            ft.Icons.SEARCH_ROUNDED,
            "標的與 K 線控制（DuckDB time_bucket 重採樣）",
            ft.Row(
                wrap=True,
                spacing=8,
                run_spacing=8,
                vertical_alignment=ft.CrossAxisAlignment.CENTER,
                controls=[
                    self.chart_region_dd,
                    self.chart_sec_dd,
                    self.chart_code_tf,
                    self.chart_interval_dd,
                    ft.FilledButton(
                        "抓取近 14 日 K 棒",
                        icon=ft.Icons.CANDLESTICK_CHART_ROUNDED,
                        on_click=lambda _: self.page.run_task(self._fetch_chart_kbars),
                    ),
                    ft.FilledTonalButton(
                        "更新規格與籌碼",
                        icon=ft.Icons.HEALTH_AND_SAFETY_OUTLINED,
                        on_click=lambda _: self.page.run_task(self._fetch_chart_inspector),
                    ),
                    ft.OutlinedButton(
                        "載入單日 Ticks",
                        icon=ft.Icons.LIST_ALT_ROUNDED,
                        on_click=lambda _: self.page.run_task(self._fetch_chart_ticks),
                    ),
                ],
            ),
        )
        self.main_body.controls = [
            controls_bar,
            build_inspector_card(info),
            build_kbar_table_card(bars, self.chart_code, self.chart_interval),
            build_ticks_card(self.chart_ticks, self.chart_code),
        ]

    def _render_radar(self) -> None:
        self.right_icon.icon = ft.Icons.RADAR_ROUNDED
        self.right_title.value = "大盤結構熱圖、即時異動訊號牆與全市場排行"
        self.pager.visible = False

        sub_buttons: list[ft.Control] = [
            ft.Chip(
                label=ft.Text("① 大盤結構熱圖", size=11),
                selected=self.radar_submode == "structure",
                on_click=lambda _: self._set_radar_submode("structure"),
            ),
            ft.Chip(
                label=ft.Text("② 即時異動訊號牆", size=11),
                selected=self.radar_submode == "signals",
                on_click=lambda _: self._set_radar_submode("signals"),
            ),
            ft.Chip(
                label=ft.Text("③ 排行與全市場篩選", size=11),
                selected=self.radar_submode == "rankings",
                on_click=lambda _: self._set_radar_submode("rankings"),
            ),
        ]

        action_controls: list[ft.Control] = []
        body_controls: list[ft.Control] = []
        if self.radar_submode == "structure":
            action_controls = [
                ft.Chip(
                    label=ft.Text("加權 IX0001", size=11),
                    selected=self.radar_index == "IX0001",
                    on_click=lambda _: self._set_radar_index("IX0001"),
                ),
                ft.Chip(
                    label=ft.Text("櫃買 IX0043", size=11),
                    selected=self.radar_index == "IX0043",
                    on_click=lambda _: self._set_radar_index("IX0043"),
                ),
                ft.FilledButton(
                    "更新大盤結構",
                    icon=ft.Icons.REFRESH_ROUNDED,
                    on_click=lambda _: self.page.run_task(self._fetch_index_structure),
                ),
            ]
            struct = self.analytics.get_index_structure(self.radar_index)
            self.count_badge.set_active_style(
                f"{len(struct['groups'])} 產業",
                active=len(struct["groups"]) > 0,
            )
            body_controls = build_index_structure_controls(struct)
        elif self.radar_submode == "signals":
            stream_on = self.stream_mgr.is_running
            action_controls = [
                ft.FilledButton(
                    "停止訊號牆" if stream_on else "啟動全市場訊號牆（零流量）",
                    icon=ft.Icons.STOP_CIRCLE_OUTLINED if stream_on else ft.Icons.BOLT_ROUNDED,
                    on_click=lambda _: self.page.run_task(self._toggle_scanner_stream),
                ),
            ]
            db_signals = self.analytics.get_recent_stream_signals(limit=80)
            merged_signals = self.live_signals[:40] if self.live_signals else db_signals
            self.count_badge.set_active_style(f"{len(merged_signals)} 筆訊號", active=len(merged_signals) > 0)
            body_controls = [build_signals_wall_card(merged_signals)]
        else:
            _, _, kw, _, _ = self._current_filters()
            action_controls = [
                self.radar_scanner_dd,
                ft.FilledTonalButton(
                    "更新排行",
                    icon=ft.Icons.LEADERBOARD_ROUNDED,
                    on_click=lambda _: self.page.run_task(self._fetch_scanner_rank),
                ),
                self.radar_daily_sort_dd,
                self.radar_min_amt_tf,
                ft.FilledButton(
                    "抓取全市場日行情",
                    icon=ft.Icons.DOWNLOAD_FOR_OFFLINE_OUTLINED,
                    on_click=lambda _: self.page.run_task(self._fetch_daily_quotes),
                ),
            ]
            scanner_rows = self.analytics.get_scanner_rankings(self.radar_scanner_type)
            daily_rows = self.analytics.get_daily_quotes_screen(
                keyword=kw,
                min_amount_m=self.radar_min_amount_m,
                sort_by=self.radar_daily_sort,
            )
            breadth_rows = self.analytics.get_daily_market_breadth(limit=5)
            self.count_badge.set_active_style(
                f"排行 {len(scanner_rows)} / 全市場 {len(daily_rows)}",
                active=bool(scanner_rows or daily_rows),
            )
            body_controls = build_scanner_and_daily_controls(
                scanner_rows,
                SCANNER_LABELS.get(self.radar_scanner_type, self.radar_scanner_type),
                daily_rows,
                breadth_rows,
            )

        toolbar = card(
            ft.Icons.TUNE_ROUNDED,
            "市場雷達模式與操作",
            ft.Column(
                spacing=8,
                controls=[
                    ft.Row(sub_buttons, wrap=True, spacing=6),
                    ft.Row(action_controls, wrap=True, spacing=8, run_spacing=8),
                ],
            ),
        )
        self.main_body.controls = [toolbar, *body_controls]

    def _render_risk(self) -> None:
        _, _, kw, _, _ = self._current_filters()
        regulatory = self.analytics.get_regulatory_lists(kw)
        credit_rows = self.analytics.get_credit_and_short_list(kw)

        self.right_icon.icon = ft.Icons.SHIELD_ROUNDED
        self.right_title.value = "風控監理（處置股 / 注意股）與資券籌碼"
        total_cnt = len(regulatory["punish"]) + len(regulatory["notice"])
        self.count_badge.set_active_style(
            f"處置 {len(regulatory['punish'])} / 注意 {len(regulatory['notice'])}", active=total_cnt > 0
        )
        self.pager.visible = False

        toolbar = card(
            ft.Icons.SECURITY_ROUNDED,
            "監理與籌碼更新",
            ft.Row(
                wrap=True,
                spacing=8,
                controls=[
                    ft.FilledButton(
                        "更新全市場處置/注意股",
                        icon=ft.Icons.GAVEL_ROUNDED,
                        on_click=lambda _: self.page.run_task(self._fetch_regulatory_only),
                    ),
                    ft.FilledTonalButton(
                        "查詢持股/自選資券與券源",
                        icon=ft.Icons.ACCOUNT_BALANCE_OUTLINED,
                        on_click=lambda _: self.page.run_task(self._fetch_tracked_credit),
                    ),
                ],
            ),
        )
        self.main_body.controls = [toolbar, *build_risk_and_credit_controls(regulatory, credit_rows)]

    def _render_sql_workbench(self) -> None:
        self.right_icon.icon = ft.Icons.TERMINAL_ROUNDED
        self.right_title.value = f"DuckDB {DUCKDB_VERSION} 唯讀 SQL 工作台（10 組分析範本）"
        self.pager.visible = False
        self.main_body.controls.clear()

        def load_preset(sql_text: str) -> None:
            self.sql_input.value = sql_text
            self._run_sql_query()

        preset_chips: list[ft.Control] = [
            ft.Chip(label=ft.Text(label, size=11), on_click=lambda _, s=sql: load_preset(s))
            for label, sql in SQL_PRESETS.values()
        ]
        run_btn = ft.FilledButton("執行 SQL", icon=ft.Icons.PLAY_ARROW_ROUNDED, on_click=self._run_sql_query)

        self.main_body.controls.extend(
            [
                build_sql_schema_strip(self.analytics.get_schema_catalog()),
                ft.Row(preset_chips, wrap=True, spacing=6, run_spacing=6),
                ft.Row([self.sql_input]),
                ft.Row([run_btn, self.sql_status], spacing=12, vertical_alignment=ft.CrossAxisAlignment.CENTER),
                self.sql_result_holder,
            ]
        )
        self._run_sql_query()

    def _run_sql_query(self, _e: object = None) -> None:
        t0 = time.perf_counter()
        try:
            cols, rows = self.analytics.run_custom_sql(self.sql_input.value or "")
        except (ReadOnlySqlError, duckdb.Error, ValueError) as ex:
            self.sql_status.value = f"SQL 錯誤：{ex}"
            self.sql_status.color = ft.Colors.ERROR
            self.page.update()
            return

        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        self.sql_cols = cols
        self.sql_rows = rows
        self.sql_ms = elapsed_ms

        self.sql_status.value = f"DuckDB {DUCKDB_VERSION} 查詢完成：{len(rows):,} 列 · 耗時 {elapsed_ms:.1f} ms"
        self.sql_status.color = ft.Colors.GREEN_800
        self.count_badge.set_active_style(f"{len(rows):,} 列", active=len(rows) > 0)
        self.sql_result_holder.controls = [build_sql_result_table(cols, rows)]
        self.page.update()

    # ---------------- 同步作業與背景非同步查詢 ----------------
    def _set_busy(self, *, busy: bool, determinate: bool = False) -> None:
        self.busy = busy
        self.sync_btn.disabled = busy
        self.export_csv_btn.disabled = busy
        self.export_json_btn.disabled = busy
        self.clear_cache_btn.disabled = busy
        self.stop_btn.visible = busy
        self.progress_bar.visible = busy
        self.progress_bar.value = 0 if determinate else None
        self.page.update()

    def _thread_progress(self, text: str, frac: float | None) -> None:
        def apply() -> None:
            self.status_text.value = text
            self.status_text.color = ft.Colors.GREEN_800
            if frac is not None:
                self.progress_bar.value = max(0.0, min(1.0, frac))
            self.page.update()

        self.loop.call_soon_threadsafe(apply)

    async def _on_sync(self) -> None:
        if self.busy:
            return
        try:
            s_date = parse_iso_date(self.start_tf)
            e_date = parse_iso_date(self.end_tf)
        except ValueError as ex:
            self._show_snack(str(ex), is_error=True)
            return
        if not s_date or not e_date:
            self._show_snack(str(InvalidDateInputError.missing_range()), is_error=True)
            return

        self._set_busy(busy=True, determinate=True)
        self.status_text.value = "準備唯讀同步…"
        self.status_text.color = ft.Colors.GREEN_800
        self.page.update()

        try:
            sync_opts = SyncOptions(
                fetch_details=bool(self.cb_details.value),
                force=bool(self.cb_force.value),
                include_positions=bool(self.cb_positions.value),
                include_regulatory=bool(self.cb_regulatory.value),
                include_index_components=bool(self.cb_index_comp.value),
                include_trading_limits=bool(self.cb_positions.value),
            )
            report: SyncReport = await asyncio.to_thread(
                self.sync_client.sync,
                self.storage,
                s_date,
                e_date,
                options=sync_opts,
                progress_cb=self._thread_progress,
            )
            self._apply_sync_report(report)
            self.cb_force.value = False
        except _OPERATIONAL_ERRORS as ex:
            self.status_text.value = f"同步失敗：{ex}"
            self.status_text.color = ft.Colors.ERROR
            self._show_snack(str(ex), is_error=True)

        self._set_busy(busy=False)
        self._refresh_view(reset_page=True)

    def _apply_sync_report(self, report: SyncReport) -> None:
        if report.cancelled:
            self.status_text.value = "已中止同步（已完成的部分已寫入 SQLite）"
            self.status_text.color = ft.Colors.ORANGE_800
        elif report.chunks_skipped_cache and report.api_calls == 0:
            self.status_text.value = "快取命中：此區間已全部保存於 SQLite（0 次 API 呼叫）"
            self.status_text.color = ft.Colors.GREEN_800
        else:
            self.status_text.value = (
                f"同步完成！已實現 {report.profit_loss_synced}（明細 {report.details_fetched}）、"
                f"持股 {report.positions_synced}、處置/注意 {report.punish_synced}/{report.notice_synced}、"
                f"大盤成分 {report.index_components_synced}（共 {report.api_calls} 次呼叫）"
            )
            self.status_text.color = ft.Colors.GREEN_800
            self._show_snack("資料已同步並快取至 SQLite")

    # ---------------- 自選股 / K線 / 雷達 / 風控操作 ----------------
    def _select_watchlist(self, wl_id: int) -> None:
        self.active_watchlist_id = wl_id
        self._refresh_view()

    def _on_create_watchlist(self, _e: object) -> None:
        name = (self.wl_group_tf.value or "").strip()
        if not name:
            self._show_snack("請輸入自選群組名稱", is_error=True)
            return
        try:
            new_id = self.storage.create_watchlist(name)
            self.active_watchlist_id = new_id
            self.wl_group_tf.value = ""
            self._refresh_view()
            self._show_snack(f"已新增自選群組「{name}」")
        except sqlite3.IntegrityError:
            self._show_snack(f"群組名稱「{name}」已存在", is_error=True)

    def _on_add_wl_item(self, _e: object) -> None:
        code = (self.wl_code_tf.value or "").strip().upper()
        if not code or not self.active_watchlist_id:
            self._show_snack("請輸入欲加入的標的代碼", is_error=True)
            return
        region = self.wl_region_dd.value if isinstance(self.wl_region_dd.value, str) else "TW"
        sec_type = self.wl_sec_dd.value if isinstance(self.wl_sec_dd.value, str) else "STK"
        self.storage.add_watchlist_item(
            self.active_watchlist_id,
            code,
            region=region,
            security_type=sec_type,
            note=(self.wl_note_tf.value or "").strip(),
        )
        self.wl_code_tf.value = ""
        self.wl_note_tf.value = ""
        self._refresh_view()
        self._show_snack(f"已將 {region}/{sec_type} {code} 加入自選")

    def _on_remove_wl_item(self, code: str, region: str, sec_type: str) -> None:
        if not self.active_watchlist_id:
            return
        self.storage.remove_watchlist_item(self.active_watchlist_id, code, region=region, security_type=sec_type)
        self._refresh_view()
        self._show_snack(f"已移出 {code}")

    def _jump_to_inspector(self, code: str, region: str, sec_type: str) -> None:
        self.chart_code = code
        self.chart_region = region
        self.chart_sec_type = sec_type
        self.chart_code_tf.value = code
        self.chart_region_dd.value = region
        self.chart_sec_dd.value = sec_type
        self.chart_ticks = []
        self._switch_mode("charts")

    async def _refresh_watchlist_snapshots(self) -> None:
        if self.busy or not self.active_watchlist_id:
            return
        items = self.storage.list_watchlist_items(self.active_watchlist_id)
        if not items:
            self._show_snack("此自選群組沒有標的", is_error=True)
            return
        targets = [(i["region"], i["security_type"], i["code"]) for i in items]
        self._set_busy(busy=True)
        try:
            snaps = await asyncio.to_thread(self.sync_client.fetch_snapshots, self.storage, targets)
            self._show_snack(f"已更新 {len(snaps)} 檔快照")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"快照更新失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    def _on_stream_event(self, payload: dict[str, Any]) -> None:
        kind = str(payload.get("kind", ""))
        if kind in ("tw_tick", "us_tick", "idx_quote"):
            key = f"{payload.get('region', 'TW')}:{payload.get('security_type', 'STK')}:{payload.get('code', '')}"
            self.live_ticks[key] = payload
        elif kind in ("tw_bidask", "us_bidask"):
            self.live_bidasks[str(payload.get("code", ""))] = payload
        elif kind == "us_halt":
            target = payload.get("code") or payload.get("exchange")
            self.live_halt_text = f"{payload.get('scope')} {target} halted={payload.get('is_halted')}"
        elif kind == "scanner_signal":
            self.live_signals.insert(0, payload)
            del self.live_signals[120:]

        if self.mode in ("watchlist", "radar"):
            self.loop.call_soon_threadsafe(self._refresh_view)

    async def _toggle_watchlist_stream(self) -> None:
        if self.stream_mgr.is_running:
            await asyncio.to_thread(self.stream_mgr.stop)
            self._show_snack("已停止即時行情串流並登出連線")
            self._refresh_view()
            return
        items = self.storage.list_watchlist_items(self.active_watchlist_id)
        targets = [(i["region"], i["security_type"], i["code"]) for i in items]
        if not targets:
            self._show_snack("請先在自選群組加入標的", is_error=True)
            return
        try:
            await asyncio.to_thread(self.stream_mgr.start, self._on_stream_event)
            cnt = await asyncio.to_thread(
                self.stream_mgr.subscribe_watchlist,
                targets,
                intraday_odd=bool(self.wl_odd_cb.value),
            )
            self._show_snack(f"零流量即時串流已啟動（共訂閱 {cnt} 個主題）")
        except _OPERATIONAL_ERRORS as ex:
            await asyncio.to_thread(self.stream_mgr.stop)
            self._show_snack(f"啟動串流失敗：{ex}", is_error=True)
        self._refresh_view()

    async def _toggle_scanner_stream(self) -> None:
        if self.stream_mgr.is_running:
            await asyncio.to_thread(self.stream_mgr.stop)
            self._show_snack("已停止即時異動訊號牆")
            self._refresh_view()
            return
        try:
            await asyncio.to_thread(self.stream_mgr.start, self._on_stream_event)
            cnt = await asyncio.to_thread(self.stream_mgr.subscribe_market_scanners)
            self._show_snack(f"全市場零流量訊號牆已啟動（{cnt} 組掃描器）")
        except _OPERATIONAL_ERRORS as ex:
            await asyncio.to_thread(self.stream_mgr.stop)
            self._show_snack(f"啟動訊號牆失敗：{ex}", is_error=True)
        self._refresh_view()

    def _sync_chart_inputs(self) -> None:
        self.chart_code = (self.chart_code_tf.value or "2330").strip().upper()
        self.chart_region = self.chart_region_dd.value if isinstance(self.chart_region_dd.value, str) else "TW"
        self.chart_sec_type = self.chart_sec_dd.value if isinstance(self.chart_sec_dd.value, str) else "STK"
        self.chart_interval = self.chart_interval_dd.value if isinstance(self.chart_interval_dd.value, str) else "15m"

    def _on_chart_interval_change(self, _e: object) -> None:
        self._sync_chart_inputs()
        self._refresh_view()

    async def _fetch_chart_kbars(self) -> None:
        if self.busy:
            return
        self._sync_chart_inputs()
        end_d = taipei_today()
        start_d = end_d - dt.timedelta(days=14)
        self._set_busy(busy=True)
        try:
            res = await asyncio.to_thread(
                self.sync_client.fetch_kbars,
                self.storage,
                self.chart_code,
                (start_d.isoformat(), end_d.isoformat()),
                region=self.chart_region,
                security_type=self.chart_sec_type,
            )
            self._show_snack(f"已載入 {self.chart_code} 共 {res['count']:,} 筆 1 分 K 棒")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"K 棒載入失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_chart_inspector(self) -> None:
        if self.busy:
            return
        self._sync_chart_inputs()
        self._set_busy(busy=True)
        try:
            await asyncio.to_thread(
                self.sync_client.fetch_contract_info,
                self.storage,
                self.chart_code,
                region=self.chart_region,
                security_type=self.chart_sec_type,
            )
            if self.chart_region == "TW" and self.chart_sec_type == "STK":
                await asyncio.to_thread(self.sync_client.fetch_credit_and_short, self.storage, [self.chart_code])
            self._show_snack(f"已更新 {self.chart_code} 商品規格與籌碼")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"規格查詢失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_chart_ticks(self) -> None:
        if self.busy:
            return
        self._sync_chart_inputs()
        trade_date = (self.end_tf.value or taipei_today().isoformat()).strip()
        self._set_busy(busy=True)
        try:
            self.chart_ticks = await asyncio.to_thread(
                self.sync_client.fetch_ticks,
                self.storage,
                self.chart_code,
                trade_date,
                region=self.chart_region,
            )
            self._show_snack(f"已載入 {self.chart_code} ({trade_date}) 最新 {len(self.chart_ticks)} 筆逐筆成交")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"Ticks 查詢失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    def _set_radar_submode(self, sub: str) -> None:
        self.radar_submode = sub
        self._refresh_view()

    def _set_radar_index(self, idx_code: str) -> None:
        self.radar_index = idx_code
        self._refresh_view()

    def _on_radar_scanner_change(self, _e: object) -> None:
        if isinstance(self.radar_scanner_dd.value, str):
            self.radar_scanner_type = self.radar_scanner_dd.value
        self._refresh_view()

    def _on_radar_daily_sort_change(self, _e: object) -> None:
        if isinstance(self.radar_daily_sort_dd.value, str):
            self.radar_daily_sort = self.radar_daily_sort_dd.value
        self._refresh_view()

    def _on_radar_min_amt_submit(self, _e: object) -> None:
        try:
            self.radar_min_amount_m = max(0.0, float((self.radar_min_amt_tf.value or "0").strip()))
        except ValueError:
            self.radar_min_amount_m = 0.0
        self._refresh_view()

    async def _fetch_index_structure(self) -> None:
        if self.busy:
            return
        self._set_busy(busy=True)
        try:
            res = await asyncio.to_thread(self.sync_client.fetch_index_components, self.storage, ("IX0001", "IX0043"))
            self._show_snack(f"已更新大盤結構：{res['entries_count']:,} 成分股 / {res['groups_count']} 產業")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"大盤結構更新失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_scanner_rank(self) -> None:
        if self.busy:
            return
        self._set_busy(busy=True)
        try:
            rows = await asyncio.to_thread(self.sync_client.fetch_scanners, self.storage, self.radar_scanner_type)
            self._show_snack(f"已更新排行榜（{len(rows)} 筆）")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"排行榜更新失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_daily_quotes(self) -> None:
        if self.busy:
            return
        self._set_busy(busy=True)
        try:
            res = await asyncio.to_thread(self.sync_client.fetch_daily_quotes, self.storage)
            self._show_snack(f"已抓取全市場日行情 {res['trade_date']}（共 {res['count']:,} 檔）")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"日行情抓取失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_regulatory_only(self) -> None:
        if self.busy:
            return
        self._set_busy(busy=True)
        try:
            res = await asyncio.to_thread(self.sync_client.fetch_regulatory, self.storage)
            self._show_snack(f"已更新處置股 {res['punish_count']} 檔 / 注意股 {res['notice_count']} 檔")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"監理更新失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    async def _fetch_tracked_credit(self) -> None:
        if self.busy:
            return
        radar = self.analytics.get_portfolio_risk_radar()
        codes = [str(r["code"]) for r in radar]
        if not codes:
            self._show_snack("目前沒有可查詢的持股或台股自選代碼", is_error=True)
            return
        self._set_busy(busy=True)
        try:
            res = await asyncio.to_thread(self.sync_client.fetch_credit_and_short, self.storage, codes)
            self._show_snack(f"已更新資券餘額 {res['credit_count']} 檔 / 或有券源 {res['short_count']} 檔")
        except _OPERATIONAL_ERRORS as ex:
            self._show_snack(f"資券查詢失敗：{ex}", is_error=True)
        self._set_busy(busy=False)
        self._refresh_view()

    # ---------------- 匯出 CSV / JSON ----------------
    def _prepare_export_payload(self) -> tuple[list[str], list[dict[str, Any]], str] | None:
        stamp = taipei_now().strftime("%Y%m%d_%H%M")
        if self.mode == "sql":
            if not self.sql_cols or not self.sql_rows:
                self._show_snack("目前沒有可匯出的 SQL 結果", is_error=True)
                return None
            fields = [str(c) for c in self.sql_cols]
            rows_out = [dict(zip(fields, r, strict=True)) for r in self.sql_rows]
            return fields, rows_out, f"dahow_sql_{stamp}"

        if self.mode == "positions":
            if not self.positions:
                self._show_snack("目前沒有持股資料可匯出", is_error=True)
                return None
            fields = [
                "code",
                "name",
                "buy_date",
                "quantity",
                "cost",
                "market_value",
                "pnl",
                "fee",
                "ex_dividends",
                "dseq",
                "cond",
            ]
            rows_out = [{"name": p["name"], **d} for p in self.positions for d in p["lots"]]
            return fields, rows_out, f"dahow_positions_{stamp}"

        s, e, kw, pf, sb = self._current_filters()
        trades = self.analytics.get_realized_trades(s, e, kw, pf, sb)
        if not trades:
            self._show_snack("目前沒有已實現交易紀錄可匯出", is_error=True)
            return None
        fields = [
            "date",
            "code",
            "name",
            "quantity",
            "sell_price",
            "sell_amount",
            "buy_cost",
            "pnl",
            "pr_ratio",
            "first_buy_date",
            "holding_days",
            "total_fee",
            "total_tax",
            "ex_dividend_amt",
            "cond",
            "dseq",
        ]
        return fields, trades, f"dahow_realized_{stamp}"

    async def _on_export_csv(self, _e: object) -> None:
        if self.busy:
            return
        payload = self._prepare_export_payload()
        if payload is None:
            return
        fields, rows_out, stem = payload
        path = await self.file_picker.save_file(
            dialog_title="匯出 CSV",
            file_name=f"{stem}.csv",
            allowed_extensions=["csv"],
        )
        if path is None or not path:
            return
        target = Path(path if path.lower().endswith(".csv") else f"{path}.csv")
        try:
            await asyncio.to_thread(write_csv, target, fields, rows_out)
            self._show_snack(f"已匯出 {len(rows_out):,} 筆至 {target}")
        except OSError as ex:
            self._show_snack(f"匯出失敗：{ex}", is_error=True)

    async def _on_export_json(self, _e: object) -> None:
        if self.busy:
            return
        payload = self._prepare_export_payload()
        if payload is None:
            return
        _, rows_out, stem = payload
        path = await self.file_picker.save_file(
            dialog_title="匯出 JSON",
            file_name=f"{stem}.json",
            allowed_extensions=["json"],
        )
        if path is None or not path:
            return
        target = Path(path if path.lower().endswith(".json") else f"{path}.json")
        try:
            await asyncio.to_thread(write_json, target, rows_out)
            self._show_snack(f"已匯出 {len(rows_out):,} 筆 JSON 至 {target}")
        except OSError as ex:
            self._show_snack(f"匯出失敗：{ex}", is_error=True)

    # ---------------- 篩選與分頁事件 ----------------
    def _on_reset_filter(self, _e: object) -> None:
        self.kw_tf.value = ""
        self.pnl_dd.value = "all"
        self.sort_dd.value = "date_desc"
        self._refresh_view(reset_page=True)

    def _go_page(self, delta: int) -> None:
        self.realized_page += delta
        self._render_realized(reset_page=False)
        self.page.update()


async def main(page: ft.Page) -> None:
    """Flet 桌面應用程式入口函式。"""
    DahowApp(page).mount()


if __name__ == "__main__":
    ft.run(main)
