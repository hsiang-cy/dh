"""帳務分析頁籤元件（頁籤 1：總覽、頁籤 2：目前持股、頁籤 3：已實現損益，全面不含勝率）。"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

import flet as ft

from ui.common import (
    BLUE_STYLE,
    LOT_SHARES,
    MONO,
    NEUTRAL_STYLE,
    ORANGE_STYLE,
    PROFIT_STYLE,
    PURPLE_STYLE,
    SOFT_GREY_STYLE,
    WHITE_STYLE,
    card,
    empty_state,
    fmt_money,
    fmt_pct,
    kpi_box,
    pill,
    pnl_style,
)

if TYPE_CHECKING:
    from analytics import OverviewKpis


def build_overview_controls(
    kpis: OverviewKpis,
    monthly: list[dict[str, Any]],
    ranking: list[dict[str, Any]],
    *,
    meta: dict[str, str],
    extras: dict[str, Any],
) -> list[ft.Control]:
    """建構總覽頁籤內容（無勝率，含風險警示、交割日曆、交易額度、月度損益與標的排行）。"""
    if kpis["trade_count"] == 0 and kpis["pos_count"] == 0:
        return [
            empty_state(
                ft.Icons.CLOUD_DOWNLOAD_OUTLINED,
                "本地 SQLite 尚無交易資料",
                "請點擊左側「同步最新資料」，系統會抓取並快取於本地 SQLite，之後開啟即免重抓。",
            )
        ]

    controls: list[ft.Control] = []

    risk_rows: list[dict[str, Any]] = extras.get("risk_rows", [])
    flagged = [r for r in risk_rows if r.get("punish_status") or r.get("notice_status") or r.get("trading_suspended")]
    if flagged:
        risk_pills: list[ft.Control] = [
            pill(
                f"{r['code']} {r['name']}（{r['tracked_from']}）"
                f"{' ' + r['punish_status'] if r['punish_status'] else ''}"
                f"{' ' + r['notice_status'] if r['notice_status'] else ''}",
                PROFIT_STYLE if r.get("punish_status") else ORANGE_STYLE,
            )
            for r in flagged[:10]
        ]
        controls.append(
            ft.Container(
                padding=12,
                border_radius=10,
                bgcolor=ft.Colors.ORANGE_50,
                border=ft.Border.all(1, ft.Colors.ORANGE_200),
                content=ft.Row(
                    wrap=True,
                    spacing=8,
                    run_spacing=6,
                    vertical_alignment=ft.CrossAxisAlignment.CENTER,
                    controls=[
                        ft.Icon(ft.Icons.WARNING_AMBER_ROUNDED, size=18, color=ft.Colors.ORANGE_800),
                        ft.Text("持股/自選監理警示：", size=12, weight=ft.FontWeight.BOLD, color=ft.Colors.ORANGE_900),
                        *risk_pills,
                    ],
                ),
            )
        )

    pl_fg = pnl_style(kpis["total_pnl"])[0]
    pos_total_with_div = kpis["pos_pnl"] + kpis["pos_ex_div"]
    pos_fg = pnl_style(kpis["pos_pnl"])[0]
    pf_str = f"{kpis['profit_factor']:.2f}" if kpis["profit_factor"] is not None else "∞"
    hold_str = f"{kpis['avg_holding_days']:.1f} 天" if kpis["avg_holding_days"] is not None else "—"
    bal_str = meta.get("last_balance", "")
    bal_val = float(bal_str) if bal_str else 0.0
    net_worth_disp = f"${bal_val + kpis['pos_mv']:,.0f}" if bal_str else fmt_money(kpis["pos_mv"])

    controls.append(
        ft.Row(
            spacing=10,
            vertical_alignment=ft.CrossAxisAlignment.START,
            controls=[
                kpi_box(
                    "總資產估算 / 銀行餘額",
                    net_worth_disp,
                    [
                        f"銀行餘額：{f'${bal_val:,.0f}' if bal_str else '—'} · 持股市值 {fmt_money(kpis['pos_mv'])}",
                        (
                            f"已實現稅費 {fmt_money(kpis['total_fee'] + kpis['total_tax'])} · "
                            f"持倉手續費 {fmt_money(kpis['pos_fee'])}"
                        ),
                    ],
                    value_color=ft.Colors.GREEN_800,
                ),
                kpi_box(
                    f"目前持股未實現（{kpis['pos_count']} 檔）",
                    fmt_money(kpis["pos_pnl"], signed=True),
                    [
                        (
                            f"累計除息 +{fmt_money(kpis['pos_ex_div'])} · "
                            f"含息 {fmt_money(pos_total_with_div, signed=True)}"
                        ),
                        f"持股成本 {fmt_money(kpis['pos_cost'])}",
                    ],
                    value_color=pos_fg,
                ),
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
                    "盈虧比 / 交易統計",
                    pf_str,
                    [
                        f"獲利 {kpis['win_count']} 筆 / 虧損 {kpis['loss_count']} 筆（共 {kpis['trade_count']} 筆）",
                        (
                            f"毛利 {fmt_money(kpis['gross_profit'])} · "
                            f"毛損 {fmt_money(kpis['gross_loss'])} · 均持 {hold_str}"
                        ),
                    ],
                    value_color=ft.Colors.BLUE_800,
                ),
            ],
        )
    )

    settlements: list[dict[str, Any]] = extras.get("settlements", [])
    trading_limits: dict[str, Any] | None = extras.get("trading_limits")
    info_strip = _build_settlement_and_limits_row(settlements, trading_limits)
    if info_strip is not None:
        controls.append(info_strip)

    if monthly:
        controls.append(_build_monthly_trend_card(monthly))
    if ranking:
        controls.append(_build_symbol_ranking_card(ranking))
    return controls


def _build_settlement_and_limits_row(
    settlements: list[dict[str, Any]],
    trading_limits: dict[str, Any] | None,
) -> ft.Container | None:
    rows: list[ft.Control] = []
    if settlements:
        s_pills: list[ft.Control] = [
            pill(
                f"T+{s['t_day']} ({s['date']}): {fmt_money(s['amount'], signed=True)}",
                BLUE_STYLE if s["amount"] else NEUTRAL_STYLE,
                mono=True,
            )
            for s in settlements
        ]
        rows.append(
            ft.Row(
                wrap=True,
                spacing=8,
                controls=[ft.Text("交割日曆：", size=12, weight=ft.FontWeight.BOLD), *s_pills],
            )
        )
    if trading_limits is not None:
        rows.append(
            ft.Row(
                wrap=True,
                spacing=8,
                controls=[
                    ft.Text(f"交易額度（{trading_limits['snapshot_date']}）：", size=12, weight=ft.FontWeight.BOLD),
                    pill(
                        f"現股可用 {fmt_money(trading_limits['trading_available'])} / "
                        f"{fmt_money(trading_limits['trading_limit'])}",
                        BLUE_STYLE,
                        mono=True,
                    ),
                    pill(f"融資可用 {fmt_money(trading_limits['margin_available'])}", WHITE_STYLE, mono=True),
                    pill(f"融券可用 {fmt_money(trading_limits['short_available'])}", WHITE_STYLE, mono=True),
                ],
            )
        )
    else:
        rows.append(
            ft.Text(
                "交易額度：Shioaji 僅於交易日 08:30–15:00 提供查詢（盤後自動略過並保留上次快取）。",
                size=11,
                color=ft.Colors.GREY_600,
            )
        )
    return ft.Container(
        padding=12,
        border_radius=8,
        bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
        border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
        content=ft.Column(spacing=6, controls=rows),
    )


def _build_monthly_trend_card(monthly: list[dict[str, Any]]) -> ft.Card:
    max_abs = max((abs(float(m["pnl"])) for m in monthly), default=1.0) or 1.0
    month_rows: list[ft.Control] = []
    for m in monthly:
        val = float(m["pnl"])
        style = pnl_style(val)
        fg = style[0]
        bar_w = max(6, int(220 * (abs(val) / max_abs)))
        month_rows.append(
            ft.Row(
                vertical_alignment=ft.CrossAxisAlignment.CENTER,
                spacing=10,
                controls=[
                    ft.Text(str(m["month"]), width=72, size=12, font_family=MONO, weight=ft.FontWeight.W_600),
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
                    pill(f"{m['trades']} 筆 · {fmt_pct(m.get('return_pct'))}", style, mono=True),
                ],
            )
        )
    return card(ft.Icons.BAR_CHART_ROUNDED, "月度已實現損益趨勢", ft.Column(spacing=6, controls=month_rows))


def _build_symbol_ranking_card(ranking: list[dict[str, Any]]) -> ft.Card:
    rank_rows: list[ft.DataRow] = []
    for r in ranking:
        style = pnl_style(float(r["pnl"]))
        fg = style[0]
        hold_txt = f"{r['avg_holding_days']:.0f}天" if r["avg_holding_days"] is not None else "—"
        rank_rows.append(
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                    ft.DataCell(ft.Text(str(r["trades"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{int(r['shares']):,}", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_money(r["buy_cost"]), size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(
                            fmt_money(r["pnl"], signed=True),
                            size=12,
                            font_family=MONO,
                            color=fg,
                            weight=ft.FontWeight.BOLD,
                        )
                    ),
                    ft.DataCell(pill(fmt_pct(r["return_pct"]), style, mono=True)),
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
            ft.DataColumn(ft.Text("均持有", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("稅費", size=12, weight=ft.FontWeight.BOLD), numeric=True),
        ],
        rows=rank_rows,
    )
    return card(
        ft.Icons.LEADERBOARD_ROUNDED,
        f"各標的損益排行（共 {len(ranking)} 檔）",
        ft.Row([table], scroll=ft.ScrollMode.AUTO),
    )


def build_positions_controls(
    positions: list[dict[str, Any]],
    settlements: list[dict[str, Any]],
    dca_rows: list[dict[str, Any]],
) -> list[ft.Control]:
    """建構目前持股頁籤（含監理標籤、逐筆買入明細、交割款與零股 vs 整張比較表）。"""
    controls: list[ft.Control] = []
    if settlements:
        s_pills: list[ft.Control] = [
            pill(
                f"T+{s['t_day']} ({s['date']}): {fmt_money(s['amount'], signed=True)}",
                BLUE_STYLE if s["amount"] else NEUTRAL_STYLE,
                mono=True,
            )
            for s in settlements
        ]
        controls.append(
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
        controls.append(
            empty_state(
                ft.Icons.INVENTORY_2_OUTLINED,
                "尚無持股資料",
                "點擊左側「同步最新資料」更新目前持股與買入明細。",
            )
        )
        return controls

    total_cost = sum(float(p["total_cost"]) for p in positions)
    total_mv = sum(float(p["market_value"]) for p in positions)
    total_pnl = sum(float(p["pnl"]) for p in positions)
    total_div = sum(float(p["total_ex_dividends"]) for p in positions)
    fg_all = pnl_style(total_pnl)[0]
    fg_div = pnl_style(total_pnl + total_div)[0]

    controls.append(
        ft.Row(
            spacing=10,
            controls=[
                kpi_box("總成本", fmt_money(total_cost), [f"共 {len(positions)} 檔"]),
                kpi_box("總市值", fmt_money(total_mv), [f"價差 {fmt_money(total_mv - total_cost, signed=True)}"]),
                kpi_box(
                    "未實現損益",
                    fmt_money(total_pnl, signed=True),
                    [fmt_pct(100 * total_pnl / total_cost if total_cost else 0)],
                    value_color=fg_all,
                ),
                kpi_box(
                    "含息總損益",
                    fmt_money(total_pnl + total_div, signed=True),
                    [f"累計除息 +{fmt_money(total_div)}"],
                    value_color=fg_div,
                ),
            ],
        )
    )

    controls.extend(_build_position_tile(p) for p in positions)
    if dca_rows:
        controls.append(_build_dca_comparison_card(dca_rows))
    return controls


def _build_position_tile(p: dict[str, Any]) -> ft.Container:
    style = pnl_style(float(p["pnl"]))
    div_style = pnl_style(float(p["total_return_with_div"]))
    pills: list[ft.Control] = [
        pill(f"{int(p['quantity']):,} 股", BLUE_STYLE, mono=True),
        pill(f"均 {p['avg_price']:g} → 現 {p['last_price']:g}", WHITE_STYLE, mono=True),
        pill(f"未實現 {fmt_money(p['pnl'], signed=True)} ({fmt_pct(p['pnl_pct'])})", style, mono=True),
    ]
    if p.get("total_ex_dividends"):
        pills.append(
            pill(
                f"除息 +{fmt_money(p['total_ex_dividends'])} · "
                f"含息 {fmt_money(p['total_return_with_div'], signed=True)} ({fmt_pct(p['return_with_div_pct'])})",
                div_style,
                mono=True,
            )
        )
    if p.get("punish_interval"):
        pills.append(pill(f"處置 {p['punish_interval']}", PROFIT_STYLE))
    if p.get("notice_date"):
        pills.append(pill(f"注意 {p['notice_date']}", ORANGE_STYLE))
    if p.get("day_trade"):
        pills.append(pill(f"當沖:{p['day_trade']}", SOFT_GREY_STYLE))

    lot_controls: list[ft.Control] = []
    for d in p["lots"]:
        l_fg = pnl_style(float(d["pnl"]))[0]
        lot_kind = "零股/定期" if int(d["quantity"]) < LOT_SHARES else "整張"
        lot_controls.append(
            ft.Row(
                spacing=10,
                controls=[
                    ft.Text(str(d["buy_date"]), size=11, font_family=MONO, width=88),
                    pill(lot_kind, WHITE_STYLE),
                    ft.Text(
                        f"{int(d['quantity']):,} 股", size=11, font_family=MONO, width=78, text_align=ft.TextAlign.RIGHT
                    ),
                    ft.Text(
                        f"成本 {fmt_money(d['cost'])}",
                        size=11,
                        font_family=MONO,
                        width=105,
                        text_align=ft.TextAlign.RIGHT,
                    ),
                    ft.Text(
                        f"損益 {fmt_money(d['pnl'], signed=True)}",
                        size=11,
                        font_family=MONO,
                        width=105,
                        color=l_fg,
                        text_align=ft.TextAlign.RIGHT,
                    ),
                    ft.Text(f"費 {fmt_money(d['fee'])}", size=11, font_family=MONO, width=68, color=ft.Colors.GREY_600),
                    ft.Text(
                        f"息 {fmt_money(d['ex_dividends'])}",
                        size=11,
                        font_family=MONO,
                        width=82,
                        color=ft.Colors.ORANGE_800 if d["ex_dividends"] else ft.Colors.GREY_500,
                    ),
                    ft.Text(f"#{d['dseq']}", size=11, font_family=MONO, color=ft.Colors.GREY_500),
                ],
            )
        )
    if not lot_controls:
        lot_controls = [ft.Text("無買入明細", size=11, color=ft.Colors.GREY_500)]

    return ft.Container(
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
            subtitle=ft.Container(
                padding=ft.Padding(0, 4, 0, 0),
                content=ft.Row(pills, wrap=True, spacing=6, run_spacing=4),
            ),
            controls=[
                ft.Container(
                    padding=ft.Padding(16, 4, 16, 12),
                    content=ft.Column(spacing=4, controls=lot_controls),
                )
            ],
        ),
    )


def _build_dca_comparison_card(dca_rows: list[dict[str, Any]]) -> ft.Card:
    table_rows = [
        ft.DataRow(
            cells=[
                ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                ft.DataCell(pill(str(r["lot_type"]), WHITE_STYLE)),
                ft.DataCell(ft.Text(str(r["buy_count"]), size=12, font_family=MONO)),
                ft.DataCell(ft.Text(f"{int(r['shares']):,}", size=12, font_family=MONO)),
                ft.DataCell(ft.Text(f"{r['avg_cost']:,.2f}", size=12, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_money(r["total_cost"]), size=12, font_family=MONO)),
                ft.DataCell(
                    ft.Text(
                        fmt_money(r["pnl_with_div"], signed=True),
                        size=12,
                        font_family=MONO,
                        color=pnl_style(float(r["pnl_with_div"]))[0],
                    )
                ),
                ft.DataCell(
                    pill(fmt_pct(r["return_with_div_pct"]), pnl_style(float(r["pnl_with_div"])), mono=True),
                ),
            ]
        )
        for r in dca_rows
    ]
    table = ft.DataTable(
        column_spacing=16,
        heading_row_height=34,
        data_row_min_height=34,
        columns=[
            ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("買入類型", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("次數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("股數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("均價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("總成本", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("含息損益", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("含息報酬", size=12, weight=ft.FontWeight.BOLD)),
        ],
        rows=table_rows,
    )
    return card(
        ft.Icons.COMPARE_ARROWS_ROUNDED,
        "零股 / 定期定額 vs 整張成本比較",
        ft.Row([table], scroll=ft.ScrollMode.AUTO),
    )


def build_realized_tile(r: dict[str, Any], detail_rows: list[dict[str, Any]]) -> ft.Container:
    """建構單筆已實現損益展開卡（含買入配對明細）。"""
    style = pnl_style(float(r["pnl"]))
    ratio_pct = float(r["pr_ratio"]) * 100.0
    tags: list[ft.Control] = [
        pill(str(r["date"]), WHITE_STYLE, mono=True),
        pill(f"{int(r['quantity']):,} 股", BLUE_STYLE, mono=True),
        pill(f"賣出 {r['sell_price']:g}", NEUTRAL_STYLE, mono=True),
        pill(f"{fmt_money(r['pnl'], signed=True)} ({ratio_pct:+.2f}%)", style, mono=True),
    ]
    if r["holding_days"] is not None:
        tags.append(pill(f"持有 {int(r['holding_days'])} 天", PURPLE_STYLE))
    if r["total_fee"] or r["total_tax"]:
        tags.append(pill(f"稅費 {fmt_money(r['total_fee'] + r['total_tax'])}", SOFT_GREY_STYLE))

    detail_controls: list[ft.Control]
    if detail_rows:
        detail_controls = [
            ft.Row(
                spacing=12,
                controls=[
                    ft.Text(f"買入日 {d['buy_date']}", size=11, font_family=MONO, width=118),
                    ft.Text(f"{int(d['quantity']):,} 股", size=11, font_family=MONO, width=78),
                    ft.Text(f"買價 {d['buy_price']:g}", size=11, font_family=MONO, width=82),
                    ft.Text(f"成本 {fmt_money(d['cost'])}", size=11, font_family=MONO, width=110),
                    ft.Text(
                        f"費 {fmt_money(d['fee'])} / 稅 {fmt_money(d['tax'])}",
                        size=11,
                        font_family=MONO,
                        width=130,
                    ),
                    ft.Text(f"委託 {d['dseq']}", size=11, font_family=MONO, color=ft.Colors.GREY_600),
                ],
            )
            for d in detail_rows
        ]
    else:
        detail_controls = [
            ft.Text("尚未同步買入明細（可勾選左側「同步逐筆買入明細」後重新同步）", size=11, color=ft.Colors.GREY_500)
        ]

    return ft.Container(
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
            subtitle=ft.Container(
                padding=ft.Padding(0, 4, 0, 0),
                content=ft.Row(tags, wrap=True, spacing=6, run_spacing=4),
            ),
            controls=[
                ft.Container(
                    padding=ft.Padding(16, 4, 16, 12),
                    content=ft.Column(spacing=4, controls=detail_controls),
                )
            ],
        ),
    )


def build_profit_loss_summary_card(summary_rows: list[dict[str, Any]]) -> ft.Card:
    """建構官方 list_profit_loss_summary 對帳表卡片。"""
    rows = [
        ft.DataRow(
            cells=[
                ft.DataCell(ft.Text(f"{r['begin_date']} ~ {r['end_date']}", size=11, font_family=MONO)),
                ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                ft.DataCell(ft.Text(f"{int(r['quantity']):,}", size=12, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_money(r["buy_cost"]), size=12, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_money(r["sell_cost"]), size=12, font_family=MONO)),
                ft.DataCell(
                    ft.Text(
                        fmt_money(r["pnl"], signed=True),
                        size=12,
                        font_family=MONO,
                        color=pnl_style(float(r["pnl"]))[0],
                        weight=ft.FontWeight.BOLD,
                    )
                ),
                ft.DataCell(pill(fmt_pct(r["pnl_pct"]), pnl_style(float(r["pnl"])), mono=True)),
            ]
        )
        for r in summary_rows[:50]
    ]
    table = ft.DataTable(
        column_spacing=16,
        heading_row_height=34,
        data_row_min_height=34,
        columns=[
            ft.DataColumn(ft.Text("區間", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("數量", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("買進成本", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("賣出收入", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("官方損益", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("報酬率", size=12, weight=ft.FontWeight.BOLD)),
        ],
        rows=rows,
    )
    return card(
        ft.Icons.FACT_CHECK_OUTLINED,
        f"官方已實現損益彙總對帳（list_profit_loss_summary，共 {len(summary_rows)} 筆）",
        ft.Row([table], scroll=ft.ScrollMode.AUTO),
    )
