"""風控監理籌碼與 DuckDB SQL 工作台頁籤元件（頁籤 7：風控籌碼、頁籤 8：SQL 工作台）。"""

from __future__ import annotations

from typing import Any

import flet as ft

from ui.common import (
    BLUE_STYLE,
    MONO,
    ORANGE_STYLE,
    PROFIT_STYLE,
    WHITE_STYLE,
    card,
    empty_state,
    fmt_price,
    format_sql_cell,
    pill,
)


def build_risk_and_credit_controls(
    regulatory: dict[str, list[dict[str, Any]]],
    credit_rows: list[dict[str, Any]],
) -> list[ft.Control]:
    """建構風控監理與籌碼頁籤（處置股、注意股自動高亮持股/自選 + 資券餘額與或有券源）。"""
    punish = regulatory.get("punish", [])
    notice = regulatory.get("notice", [])
    controls: list[ft.Control] = []

    if not punish and not notice and not credit_rows:
        return [
            empty_state(
                ft.Icons.SHIELD_OUTLINED,
                "尚無處置股、注意股或資券快取資料",
                "請點擊上方「更新處置/注意股」或「查詢持股/自選資券」載入最新監理與籌碼資訊。",
            )
        ]

    if punish:
        p_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(
                        ft.Row(
                            spacing=6,
                            tight=True,
                            controls=[
                                ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600),
                                *([pill(str(r["tracked_from"]), PROFIT_STYLE)] if r.get("tracked_from") else []),
                            ],
                        )
                    ),
                    ft.DataCell(ft.Text(f"{r['start_date']} ~ {r['end_date']}", size=11, font_family=MONO)),
                    ft.DataCell(pill(str(r["interval"] or "—"), ORANGE_STYLE)),
                    ft.DataCell(
                        ft.Text(
                            f"{r['unit_limit']:g}" if r.get("unit_limit") is not None else "—",
                            size=12,
                            font_family=MONO,
                        )
                    ),
                    ft.DataCell(
                        ft.Text(
                            f"{r['total_limit']:g}" if r.get("total_limit") is not None else "—",
                            size=12,
                            font_family=MONO,
                        )
                    ),
                    ft.DataCell(ft.Text(str(r.get("description", ""))[:56], size=11)),
                ]
            )
            for r in punish[:80]
        ]
        p_tbl = ft.DataTable(
            column_spacing=14,
            heading_row_height=34,
            data_row_min_height=34,
            columns=[
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("處置期間", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("撮合間隔", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("單筆上限", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("單日上限", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("處置說明", size=12, weight=ft.FontWeight.BOLD)),
            ],
            rows=p_rows,
        )
        controls.append(
            card(
                ft.Icons.GAVEL_ROUNDED,
                f"全市場現行處置股（共 {len(punish)} 檔，持股/自選優先置頂）",
                ft.Row([p_tbl], scroll=ft.ScrollMode.AUTO),
            )
        )

    if notice:
        n_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(
                        ft.Row(
                            spacing=6,
                            tight=True,
                            controls=[
                                ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600),
                                *([pill(str(r["tracked_from"]), ORANGE_STYLE)] if r.get("tracked_from") else []),
                            ],
                        )
                    ),
                    ft.DataCell(ft.Text(str(r["announced_date"]), size=11, font_family=MONO)),
                    ft.DataCell(ft.Text(fmt_price(r.get("close")), size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(str(r.get("reason", ""))[:72], size=11)),
                ]
            )
            for r in notice[:80]
        ]
        n_tbl = ft.DataTable(
            column_spacing=14,
            heading_row_height=34,
            data_row_min_height=34,
            columns=[
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("公告日", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("收盤價", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("注意原因", size=12, weight=ft.FontWeight.BOLD)),
            ],
            rows=n_rows,
        )
        controls.append(
            card(
                ft.Icons.NOTIFICATION_IMPORTANT_OUTLINED,
                f"全市場注意股清單（共 {len(notice)} 檔，持股/自選優先置頂）",
                ft.Row([n_tbl], scroll=ft.ScrollMode.AUTO),
            )
        )

    if credit_rows:
        c_rows = [
            ft.DataRow(
                cells=[
                    ft.DataCell(ft.Text(f"{r['code']} {r['name']}", size=12, weight=ft.FontWeight.W_600)),
                    ft.DataCell(ft.Text(f"{int(r['margin_unit']):,}", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{int(r['margin_loan_ratio'])}%", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{int(r['short_unit']):,}", size=12, font_family=MONO)),
                    ft.DataCell(ft.Text(f"{int(r['short_margin_ratio'])}%", size=12, font_family=MONO)),
                    ft.DataCell(
                        ft.Text(
                            f"{int(r['short_stock_source']):,}" if r.get("short_stock_source") is not None else "—",
                            size=12,
                            font_family=MONO,
                        )
                    ),
                    ft.DataCell(ft.Text(str(r.get("update_time", "")), size=11, font_family=MONO)),
                ]
            )
            for r in credit_rows
        ]
        c_tbl = ft.DataTable(
            column_spacing=14,
            heading_row_height=34,
            data_row_min_height=34,
            columns=[
                ft.DataColumn(ft.Text("標的", size=12, weight=ft.FontWeight.BOLD)),
                ft.DataColumn(ft.Text("融資餘額(張)", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("融資成數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("融券餘額(張)", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("融券成數", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("或有券源", size=12, weight=ft.FontWeight.BOLD), numeric=True),
                ft.DataColumn(ft.Text("更新時間", size=12, weight=ft.FontWeight.BOLD)),
            ],
            rows=c_rows,
        )
        controls.append(
            card(
                ft.Icons.ACCOUNT_BALANCE_OUTLINED,
                f"資券餘額與或有券源（共 {len(credit_rows)} 檔）",
                ft.Row([c_tbl], scroll=ft.ScrollMode.AUTO),
            )
        )
    return controls


def build_sql_schema_strip(schema_catalog: list[dict[str, Any]]) -> ft.Control:
    """建構 SQL 工作台可用視圖與資料表快覽列。"""
    chips: list[ft.Control] = [
        pill(
            f"{item['name']}",
            BLUE_STYLE if item["kind"] == "VIEW" else WHITE_STYLE,
            mono=True,
        )
        for item in schema_catalog
    ]
    return ft.ExpansionTile(
        title=ft.Text(
            f"Schema 與 View 瀏覽器（共 {len(schema_catalog)} 項，藍底為分析視圖）", size=12, weight=ft.FontWeight.W_600
        ),
        controls=[
            ft.Container(
                padding=ft.Padding(8, 4, 8, 10),
                content=ft.Row(chips, wrap=True, spacing=6, run_spacing=6),
            )
        ],
    )


def build_sql_result_table(cols: list[str], rows: list[tuple[Any, ...]]) -> ft.Control:
    """建構 DuckDB SQL 查詢結果表格。"""
    if not cols:
        return ft.Text("查詢無回傳欄位", size=12, color=ft.Colors.GREY_500)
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
                            format_sql_cell(v),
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
    return ft.Row([dt_table], scroll=ft.ScrollMode.AUTO)
