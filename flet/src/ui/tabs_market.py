"""市場行情與大盤雷達頁籤元件（頁籤 4：自選看盤、頁籤 5：K線健檢、頁籤 6：大盤雷達）。"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

import flet as ft

from ui.common import (
    BLUE_STYLE,
    MONO,
    NEUTRAL_STYLE,
    ORANGE_STYLE,
    PROFIT_STYLE,
    PURPLE_STYLE,
    WHITE_STYLE,
    card,
    empty_state,
    fmt_money,
    fmt_pct,
    fmt_price,
    pill,
    pnl_style,
)

if TYPE_CHECKING:
    from collections.abc import Callable


def build_watchlist_table(
    quotes: list[dict[str, Any]],
    live_ticks: dict[str, dict[str, Any]],
    *,
    on_inspect: Callable[[str, str, str], None],
    on_remove: Callable[[str, str, str], None],
) -> ft.Control:
    """建構自選股報價表（結合 SQLite 快照與零流量即時推播覆寫）。"""
    if not quotes:
        return empty_state(
            ft.Icons.STAR_BORDER_ROUNDED,
            "此自選群組尚無標的",
            "請在上方輸入代碼（如 2330、IX0001、AAPL、NDX）加入追蹤。",
        )

    rows: list[ft.DataRow] = []
    for q in quotes:
        region = str(q["region"])
        sec_type = str(q["security_type"])
        code = str(q["code"])
        key = f"{region}:{sec_type}:{code}"
        live = live_ticks.get(key)

        close_val = live.get("close") if live is not None and live.get("close") is not None else q.get("close")
        chg_val = (
            live.get("price_chg") if live is not None and live.get("price_chg") is not None else q.get("change_price")
        )
        pct_val = live.get("pct_chg") if live is not None and live.get("pct_chg") is not None else q.get("change_rate")
        vol_val = (
            live.get("total_volume")
            if live is not None and live.get("total_volume") is not None
            else q.get("total_volume")
        )
        session_str = str((live.get("session") if live is not None else None) or q.get("session") or "")

        style = pnl_style(float(chg_val) if chg_val is not None else None)
        fg = style[0]

        badges: list[ft.Control] = [
            pill(f"{region}/{sec_type}", BLUE_STYLE if region == "US" else WHITE_STYLE, mono=True)
        ]
        if live is not None:
            badges.append(pill("LIVE", PROFIT_STYLE, mono=True))
        if q.get("punish_interval"):
            badges.append(pill(f"處置 {q['punish_interval']}", PROFIT_STYLE))
        if q.get("notice_date"):
            badges.append(pill("注意", ORANGE_STYLE))
        if session_str and region == "US":
            badges.append(pill(session_str, PURPLE_STYLE, mono=True))

        rows.append(
            ft.DataRow(
                cells=[
                    ft.DataCell(
                        ft.Column(
                            spacing=2,
                            tight=True,
                            controls=[
                                ft.Text(f"{code} {q['name']}", size=12, weight=ft.FontWeight.W_600),
                                ft.Row(badges, spacing=4, tight=True),
                            ],
                        )
                    ),
                    ft.DataCell(
                        ft.Text(fmt_price(close_val), size=13, font_family=MONO, weight=ft.FontWeight.BOLD, color=fg)
                    ),
                    ft.DataCell(
                        ft.Text(
                            f"{chg_val:+,.2f}" if chg_val is not None else "—",
                            size=12,
                            font_family=MONO,
                            color=fg,
                        )
                    ),
                    ft.DataCell(pill(fmt_pct(pct_val), style, mono=True)),
                    ft.DataCell(ft.Text(fmt_price(q.get("buy_price")), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(q.get("sell_price")), size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(f"{int(vol_val):,}" if vol_val is not None else "—", size=12, font_family=MONO)
                    ),
                    ft.DataCell(
                        ft.Row(
                            spacing=2,
                            tight=True,
                            controls=[
                                ft.IconButton(
                                    icon=ft.Icons.CANDLESTICK_CHART_ROUNDED,
                                    icon_size=18,
                                    tooltip="檢視 K 線與規格",
                                    on_click=lambda _, c=code, r=region, s=sec_type: on_inspect(c, r, s),
                                ),
                                ft.IconButton(
                                    icon=ft.Icons.DELETE_OUTLINE_ROUNDED,
                                    icon_size=18,
                                    tooltip="移出自選",
                                    on_click=lambda _, c=code, r=region, s=sec_type: on_remove(c, r, s),
                                ),
                            ],
                        )
                    ),
                ]
            )
        )

    table = ft.DataTable(
        column_spacing=14,
        heading_row_height=36,
        data_row_min_height=48,
        columns=[
            ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("現價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("漲跌", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("漲跌幅", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("委買", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("委賣", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("總量", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("操作", size=12, weight=ft.FontWeight.BOLD)),
        ],
        rows=rows,
    )
    return ft.Row([table], scroll=ft.ScrollMode.AUTO)


def build_bidask_ladder_card(live_bidasks: dict[str, dict[str, Any]]) -> ft.Control:
    """建構五檔委買委賣報價梯卡片（即時串流推送時更新）。"""
    if not live_bidasks:
        return card(
            ft.Icons.VIEW_LIST_ROUNDED,
            "即時五檔報價梯（BidAsk）",
            ft.Text(
                "啟動上方「零流量即時串流」後，盤中將顯示最新五檔委買委賣價量。", size=12, color=ft.Colors.GREY_600
            ),
        )

    tiles: list[ft.Control] = []
    for code, ba in list(live_bidasks.items())[:6]:
        bids = list(zip(ba.get("bid_price", []), ba.get("bid_volume", []), strict=False))
        asks = list(zip(ba.get("ask_price", []), ba.get("ask_volume", []), strict=False))
        level_rows: list[ft.Control] = [
            ft.Row(
                spacing=12,
                controls=[
                    ft.Text(
                        f"買 {idx + 1}: {fmt_price(bp)} ({bv:,})",
                        size=11,
                        font_family=MONO,
                        color=ft.Colors.RED_700,
                        width=155,
                    ),
                    ft.Text(
                        f"賣 {idx + 1}: {fmt_price(ap)} ({av:,})",
                        size=11,
                        font_family=MONO,
                        color=ft.Colors.GREEN_800,
                        width=155,
                    ),
                ],
            )
            for idx, ((bp, bv), (ap, av)) in enumerate(zip(bids, asks, strict=False))
        ]
        tiles.append(
            ft.Container(
                padding=10,
                border_radius=8,
                bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
                border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
                content=ft.Column(
                    spacing=4,
                    controls=[
                        ft.Text(f"{code} 五檔（{ba.get('time', '')}）", size=12, weight=ft.FontWeight.BOLD),
                        *level_rows,
                    ],
                ),
            )
        )
    return card(
        ft.Icons.VIEW_LIST_ROUNDED, "即時五檔報價梯（BidAsk）", ft.Row(tiles, wrap=True, spacing=10, run_spacing=10)
    )


def build_kbar_table_card(bars: list[dict[str, Any]], code: str, interval: str) -> ft.Card:
    """建構 DuckDB time_bucket 多週期 K 棒與 VWAP 檢視表。"""
    if not bars:
        return card(
            ft.Icons.CANDLESTICK_CHART_ROUNDED,
            f"{code} K 線資料（{interval}）",
            ft.Text(
                "本地尚未快取此標的之 1 分 K 棒，請點擊上方「抓取 K 棒」從 Shioaji 載入。",
                size=12,
                color=ft.Colors.GREY_600,
            ),
        )

    max_vol = max((int(b["volume"] or 0) for b in bars), default=1) or 1
    rows: list[ft.DataRow] = []
    for b in bars[:80]:
        o_val = float(b["open"])
        c_val = float(b["close"])
        chg = c_val - o_val
        fg = pnl_style(chg)[0]
        vol = int(b["volume"] or 0)
        bar_w = max(4, int(90 * (vol / max_vol)))
        rows.append(
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(str(b["bar_time"]), size=11, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(o_val), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(float(b["high"])), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(float(b["low"])), size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(fmt_price(c_val), size=12, font_family=MONO, color=fg, weight=ft.FontWeight.BOLD)
                    ),
                    ft.DataCell(ft.Text(fmt_price(b.get("vwap")), size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Row(
                            spacing=6,
                            tight=True,
                            controls=[
                                ft.Container(
                                    width=bar_w,
                                    height=10,
                                    border_radius=3,
                                    bgcolor=ft.Colors.RED_400 if chg >= 0 else ft.Colors.GREEN_600,
                                ),
                                ft.Text(f"{vol:,}", size=11, font_family=MONO),
                            ],
                        )
                    ),
                ]
            )
        )
    table = ft.DataTable(
        column_spacing=14,
        heading_row_height=34,
        data_row_min_height=32,
        columns=[
            ft.DataColumn(ft.Text("時間區間", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("開盤", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("最高", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("最低", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("收盤", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("VWAP", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("成交量", size=12, weight=ft.FontWeight.BOLD)),
        ],
        rows=rows,
    )
    return card(
        ft.Icons.CANDLESTICK_CHART_ROUNDED,
        f"{code} DuckDB 重採樣 K 線（{interval}，顯示最新 {len(rows)} 根）",
        ft.Row([table], scroll=ft.ScrollMode.AUTO),
    )


def build_inspector_card(info: dict[str, Any]) -> ft.Card:
    """建構個股規格與籌碼健檢卡（台股漲跌停/當沖/資券/券源；美股 RBICS/ETF 費用率）。"""
    cat = info.get("catalog")
    snap = info.get("snapshot")
    credit = info.get("credit")
    short = info.get("short_source")
    punish = info.get("punish") or []
    notice = info.get("notice") or []

    lines: list[ft.Control] = []
    if cat is None and snap is None:
        lines.append(
            ft.Text(
                "本地尚無此標的規格快取，請點擊「更新規格與籌碼」向 Shioaji 查詢。", size=12, color=ft.Colors.GREY_600
            )
        )
    if cat is not None:
        tags: list[ft.Control] = [
            pill(f"{cat['region']}/{cat['security_type']} {cat['exchange']}", BLUE_STYLE, mono=True),
            pill(f"幣別 {cat['currency']}", WHITE_STYLE, mono=True),
        ]
        if cat.get("day_trade"):
            tags.append(pill(f"當沖: {cat['day_trade']}", PURPLE_STYLE))
        if cat.get("etf_constituent"):
            tags.append(pill("ETF成分股", WHITE_STYLE))
        if cat.get("trading_suspended"):
            tags.append(pill("暫停交易", PROFIT_STYLE))
        lines.append(
            ft.Text(f"{cat['code']} {cat['name']}（{cat.get('category', '')}）", size=14, weight=ft.FontWeight.BOLD)
        )
        lines.append(ft.Row(tags, wrap=True, spacing=6, run_spacing=4))
        if cat["region"] == "TW":
            lines.append(
                ft.Text(
                    f"參考價 {fmt_price(cat.get('reference'))} · 漲停 {fmt_price(cat.get('limit_up'))} · "
                    f"跌停 {fmt_price(cat.get('limit_down'))} · 融資成數 {cat.get('margin_loan_ratio') or '—'} · "
                    f"融券成數 {cat.get('short_margin_ratio') or '—'}",
                    size=12,
                    font_family=MONO,
                )
            )
        else:
            lines.append(
                ft.Text(
                    f"參考價 {fmt_price(cat.get('reference'))} · 產業 {cat.get('industry_l1') or '—'} / "
                    f"{cat.get('industry_l2') or '—'} · ETF 費用率 {cat.get('expense_ratio') or '—'} · "
                    f"配息頻率 {cat.get('dividend_frequency') or '—'}",
                    size=12,
                    font_family=MONO,
                )
            )
    if credit is not None or short is not None:
        credit_txt = (
            f"融資餘額 {credit['margin_unit']:,} 張（{credit['margin_loan_ratio']}%） · "
            f"融券餘額 {credit['short_unit']:,} 張（{credit['short_margin_ratio']}%）"
            if credit is not None
            else "資券餘額：尚未查詢"
        )
        short_txt = f" · 或有券源 {short['short_stock_source']:,} 張" if short is not None else ""
        lines.append(ft.Text(credit_txt + short_txt, size=12, font_family=MONO, color=ft.Colors.BLUE_800))
    if punish:
        lines.append(
            pill(
                f"處置中：{punish[0]['start_date']} ~ {punish[0]['end_date']}（{punish[0]['interval']}）",
                PROFIT_STYLE,
            )
        )
    if notice:
        lines.append(pill(f"注意股（{notice[0]['announced_date']}）：{notice[0]['reason'][:48]}", ORANGE_STYLE))

    return card(
        ft.Icons.HEALTH_AND_SAFETY_OUTLINED,
        f"個股規格與籌碼健檢（{info['code']}）",
        ft.Column(spacing=6, controls=lines),
    )


def build_ticks_card(ticks: list[dict[str, Any]], code: str) -> ft.Card:
    """建構單日逐筆成交明細卡片。"""
    if not ticks:
        return card(
            ft.Icons.LIST_ALT_ROUNDED,
            f"{code} 單日逐筆成交（Ticks）",
            ft.Text(
                "點擊上方「載入逐筆 Ticks」按需查詢（注意：台股盤中每日限 10 次，建議盤後使用）。",
                size=12,
                color=ft.Colors.GREY_600,
            ),
        )
    rows = [
        ft.DataRow(
            cells=[
                ft.DataCell(ft.Text(str(t["ts"]), size=11, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_price(t["close"]), size=12, font_family=MONO, weight=ft.FontWeight.BOLD)),
                ft.DataCell(ft.Text(f"{int(t['volume']):,}", size=12, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_price(t.get("bid_price")), size=12, font_family=MONO)),
                ft.DataCell(ft.Text(fmt_price(t.get("ask_price")), size=12, font_family=MONO)),
                ft.DataCell(ft.Text(str(t["tick_type"]), size=11, font_family=MONO)),
            ]
        )
        for t in reversed(ticks[-60:])
    ]
    table = ft.DataTable(
        column_spacing=14,
        heading_row_height=32,
        data_row_min_height=30,
        columns=[
            ft.DataColumn(ft.Text("時間戳記(ns)", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("成交價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("成交量", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("委買", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("委賣", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("內外盤", size=12, weight=ft.FontWeight.BOLD)),
        ],
        rows=rows,
    )
    return card(
        ft.Icons.LIST_ALT_ROUNDED,
        f"{code} 單日逐筆成交（顯示最新 {len(rows)} 筆）",
        ft.Row([table], scroll=ft.ScrollMode.AUTO),
    )


def build_index_structure_controls(struct: dict[str, Any]) -> list[ft.Control]:
    """建構大盤 32 產業類股結構與前 25 正/負點數貢獻成分股視圖。"""
    groups: list[dict[str, Any]] = struct.get("groups", [])
    top_pos: list[dict[str, Any]] = struct.get("top_positive", [])
    top_neg: list[dict[str, Any]] = struct.get("top_negative", [])
    idx_code = str(struct.get("index_code", "IX0001"))

    if not groups:
        return [
            empty_state(
                ft.Icons.GRID_VIEW_ROUNDED,
                f"尚無 {idx_code} 大盤結構資料",
                "請點擊上方「更新大盤結構」抓取 1,000+ 成分股與 32 產業類股漲跌廣度。",
            )
        ]

    max_pts = max((abs(float(g["points"] or 0.0)) for g in groups), default=1.0) or 1.0
    industry_rows: list[ft.Control] = []
    for g in groups:
        pts = float(g["points"] or 0.0)
        chg = float(g["weighted_pct_chg"] or 0.0)
        style = pnl_style(pts)
        fg = style[0]
        bar_w = max(5, int(180 * (abs(pts) / max_pts)))
        share_pct = float(g["amount_share_bps"] or 0) / 100.0
        industry_rows.append(
            ft.Row(
                spacing=8,
                vertical_alignment=ft.CrossAxisAlignment.CENTER,
                controls=[
                    ft.Text(f"{g['name']}（{g['item_count']}）", width=138, size=12, weight=ft.FontWeight.W_600),
                    ft.Container(
                        width=186,
                        height=13,
                        border_radius=4,
                        bgcolor=ft.Colors.GREY_100,
                        alignment=ft.Alignment(-1, 0),
                        content=ft.Container(
                            width=bar_w,
                            height=13,
                            border_radius=4,
                            bgcolor=ft.Colors.RED_400 if pts >= 0 else ft.Colors.GREEN_600,
                        ),
                    ),
                    ft.Text(
                        f"{pts:+.2f} 點", width=86, size=12, font_family=MONO, color=fg, text_align=ft.TextAlign.RIGHT
                    ),
                    pill(fmt_pct(chg), style, mono=True),
                    ft.Text(
                        f"成交占比 {share_pct:.1f}%", width=102, size=11, font_family=MONO, color=ft.Colors.GREY_700
                    ),
                    ft.Text(
                        f"漲{g['advance_count']} / 跌{g['decline_count']} / 平{g['unchanged_count']}",
                        size=11,
                        font_family=MONO,
                        color=ft.Colors.GREY_600,
                    ),
                ],
            )
        )

    def _contrib_table(title: str, items: list[dict[str, Any]]) -> ft.Card:
        t_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(f"{e['code']} {e['name']}", size=12, weight=ft.FontWeight.W_600)),
                    ft.DataCell(ft.Text(fmt_price(e.get("price")), size=12, font_family=MONO)),
                    ft.DataCell(pill(fmt_pct(e.get("pct_chg")), pnl_style(e.get("pct_chg")), mono=True)),
                    ft.DataCell(
                        ft.Text(
                            f"{float(e['points'] or 0.0):+.2f}",
                            size=12,
                            font_family=MONO,
                            color=pnl_style(e.get("points"))[0],
                            weight=ft.FontWeight.BOLD,
                        )
                    ),
                    ft.DataCell(
                        ft.Text(f"{float(e['reference_weight_ppm'] or 0) / 10000.0:.2f}%", size=11, font_family=MONO)
                    ),
                ]
            )
            for e in items[:15]
        ]
        tbl = ft.DataTable(
            column_spacing=12,
            heading_row_height=32,
            data_row_min_height=32,
            columns=[
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("現價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("漲跌幅", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("貢獻點數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("權重", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ],
            rows=t_rows,
        )
        return card(ft.Icons.TRENDING_UP_ROUNDED, title, ft.Row([tbl], scroll=ft.ScrollMode.AUTO))

    return [
        card(
            ft.Icons.GRID_VIEW_ROUNDED,
            f"{idx_code} 產業類股點數貢獻與漲跌廣度（共 {len(groups)} 類）",
            ft.Column(spacing=5, controls=industry_rows),
        ),
        _contrib_table(f"{idx_code} 前 15 大正貢獻權值股", top_pos),
        _contrib_table(f"{idx_code} 前 15 大負貢獻權值股", top_neg),
    ]


def build_scanner_and_daily_controls(
    scanner_rows: list[dict[str, Any]],
    scanner_label: str,
    daily_rows: list[dict[str, Any]],
    breadth_rows: list[dict[str, Any]],
) -> list[ft.Control]:
    """建構 6 種排行榜與全市場 daily_quotes 篩選視圖。"""
    controls: list[ft.Control] = []

    if breadth_rows:
        b = breadth_rows[0]
        controls.append(
            ft.Container(
                padding=10,
                border_radius=8,
                bgcolor=ft.Colors.SURFACE_CONTAINER_LOW,
                border=ft.Border.all(1, ft.Colors.OUTLINE_VARIANT),
                content=ft.Row(
                    wrap=True,
                    spacing=8,
                    controls=[
                        ft.Text(f"全市場日行情廣度（{b['trade_date']}）：", size=12, weight=ft.FontWeight.BOLD),
                        pill(f"共 {int(b['stock_count']):,} 檔", WHITE_STYLE, mono=True),
                        pill(f"總成交額 {float(b['total_amount']) / 1e8:,.1f} 億", BLUE_STYLE, mono=True),
                        pill(f"收紅 {int(b['red_count']):,}", PROFIT_STYLE, mono=True),
                        pill(f"收黑 {int(b['green_count']):,}", NEUTRAL_STYLE, mono=True),
                        pill(f"均振幅 {b['avg_amplitude_pct']}%", ORANGE_STYLE, mono=True),
                    ],
                ),
            )
        )

    if scanner_rows:
        s_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(str(r["rank_pos"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                    ft.DataCell(ft.Text(fmt_price(r.get("close")), size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(
                            f"{r['change_price']:+,.2f}" if r.get("change_price") is not None else "—",
                            size=12,
                            font_family=MONO,
                            color=pnl_style(r.get("change_price"))[0],
                        )
                    ),
                    ft.DataCell(ft.Text(f"{int(r['total_volume'] or 0):,}", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{float(r['total_amount'] or 0) / 1e8:,.2f} 億", size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(
                            f"{r['rank_value']:,.2f}" if r.get("rank_value") is not None else "—",
                            size=12,
                            font_family=MONO,
                        )
                    ),
                ]
            )
            for r in scanner_rows[:40]
        ]
        s_table = ft.DataTable(
            column_spacing=14,
            heading_row_height=34,
            data_row_min_height=32,
            columns=[
                ft.DataColumn(ft.Text("#", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("收盤", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("漲跌", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("總量", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("成交額", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("排行值", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ],
            rows=s_rows,
        )
        controls.append(
            card(
                ft.Icons.LEADERBOARD_ROUNDED,
                f"Shioaji 排行榜：{scanner_label}（{len(scanner_rows)} 筆）",
                ft.Row([s_table], scroll=ft.ScrollMode.AUTO),
            )
        )
    else:
        controls.append(
            card(
                ft.Icons.LEADERBOARD_ROUNDED,
                f"Shioaji 排行榜：{scanner_label}",
                ft.Text(
                    "點擊上方「更新排行」抓取最新市場排行榜（支援 6 種 ScannerType）。",
                    size=12,
                    color=ft.Colors.GREY_600,
                ),
            )
        )

    if daily_rows:
        d_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                    ft.DataCell(ft.Text(fmt_price(r["open"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(r["high"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(r["low"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(r["close"]), size=12, font_family=MONO, weight=ft.FontWeight.BOLD)),
                    ft.DataCell(pill(fmt_pct(r["intraday_chg_pct"]), pnl_style(r["intraday_chg_pct"]), mono=True)),
                    ft.DataCell(ft.Text(f"{r['amplitude_pct']:.2f}%", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_money(r["volume"]), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{float(r['amount']) / 1e8:,.2f} 億", size=12, font_family=MONO)),
                ]
            )
            for r in daily_rows[:60]
        ]
        d_table = ft.DataTable(
            column_spacing=14,
            heading_row_height=34,
            data_row_min_height=32,
            columns=[
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("開盤", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("最高", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("最低", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("收盤", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("日內漲跌", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("振幅", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("量(張)", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("成交額", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ],
            rows=d_rows,
        )
        controls.append(
            card(
                ft.Icons.FILTER_ALT_ROUNDED,
                f"全市場日行情篩選（daily_quotes，顯示 {len(d_rows)} 檔）",
                ft.Row([d_table], scroll=ft.ScrollMode.AUTO),
            )
        )
    return controls


def build_signals_wall_card(signals: list[dict[str, Any]]) -> ft.Card:
    """建構全市場即時異動訊號牆卡片（漲跌停、急拉急殺、單筆爆量）。"""
    if not signals:
        return card(
            ft.Icons.BOLT_ROUNDED,
            "全市場即時異動訊號牆（零流量推播）",
            ft.Text(
                "點擊上方「啟動全市場訊號牆」訂閱 TSE/OTC 漲跌停、急拉急殺與單筆爆量推播。",
                size=12,
                color=ft.Colors.GREY_600,
            ),
        )
    rows = [
        ft.DataRow(
            cells=[
                ft.DataCell(ft.Text(str(s["received_at"]), size=11, font_family=MONO)),
                ft.DataCell(pill(str(s["scanner_id"]), PURPLE_STYLE, mono=True)),
                ft.DataCell(
                    ft.Text(f"{s['exchange']} {s['code']}", size=12, font_family=MONO, weight=ft.FontWeight.W_600)
                ),
                ft.DataCell(ft.Text(fmt_price(s.get("close")), size=12, font_family=MONO)),
                ft.DataCell(pill(fmt_pct(s.get("pct_chg")), pnl_style(s.get("pct_chg")), mono=True)),
                ft.DataCell(ft.Text(f"{int(s['volume'] or 0):,}", size=12, font_family=MONO)),
            ]
        )
        for s in signals[:80]
    ]
    tbl = ft.DataTable(
        column_spacing=14,
        heading_row_height=34,
        data_row_min_height=32,
        columns=[
            ft.DataColumn(ft.Text("時間", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("訊號類型", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("成交價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
            ft.DataColumn(ft.Text("漲跌幅", size=12, weight=ft.FontWeight.BOLD)),
            ft.DataColumn(ft.Text("量", size=12, weight=ft.FontWeight.BOLD), numeric=True),
        ],
        rows=rows,
    )
    return card(
        ft.Icons.BOLT_ROUNDED,
        f"全市場即時異動訊號牆（最新 {len(rows)} 筆）",
        ft.Row([tbl], scroll=ft.ScrollMode.AUTO),
    )
