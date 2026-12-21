"""命令列工具：以唯讀模式查詢永豐金證券歷史已實現損益、目前持股與交割款。"""

from __future__ import annotations

import argparse
import datetime as dt
import os

import shioaji as sj

from storage import taipei_today


def main() -> None:
    """執行唯讀命令列查詢並輸出結果。"""
    today = taipei_today()
    default_start = (today - dt.timedelta(days=365)).isoformat()
    default_end = today.isoformat()

    parser = argparse.ArgumentParser(description="查詢永豐金證券歷史交易紀錄與持倉明細（唯讀）")
    parser.add_argument("--start", default=default_start, help=f"起始日期 YYYY-MM-DD（預設 {default_start}）")
    parser.add_argument("--end", default=default_end, help=f"結束日期 YYYY-MM-DD（預設 {default_end}）")
    args = parser.parse_args()

    api = sj.Shioaji(simulation=False)
    try:
        api.login(
            api_key=os.environ["SJ_API_KEY"],
            secret_key=os.environ["SJ_SEC_KEY"],
            subscribe_trade=False,
        )
        acc = api.stock_account
        if acc is None:
            print("找不到股票帳戶。")
            return
        print(f"=== 帳號狀態 === signed={acc.signed}")

        print(f"\n=== 已實現損益（精確股數） {args.start} ~ {args.end} ===")
        pl_share = [
            item
            for item in api.list_profit_loss(acc, args.start, args.end, unit=sj.Unit.Share)
            if isinstance(item, sj.StockProfitLoss)
        ]
        if not pl_share:
            print("（無紀錄）")
        for item in pl_share:
            print(
                f"  [{item.date}] {item.code} | 數量={item.quantity:,}股 | 成交價={item.price} | "
                f"損益={item.pnl:+,.0f} ({item.pr_ratio:+.2%}) | {item.cond.value} | 委託書號={item.dseq}"
            )

        print(f"\n=== 已實現損益彙總 {args.start} ~ {args.end} ===")
        summary = api.list_profit_loss_summary(acc, args.start, args.end)
        summary_dict = dict(summary)
        total = summary_dict.get("total")
        if total:
            print(
                f"  總計: 付出成本={total.buy_cost:,.0f} | 賣出收入={total.sell_cost:,.0f} | "
                f"總損益={total.pnl:+,.0f} | 損益比={total.pr_ratio:+.2f}%"
            )

        print("\n=== 目前持股（精確股數）與買入明細 ===")
        positions = [pos for pos in api.list_positions(acc, unit=sj.Unit.Share) if isinstance(pos, sj.StockPosition)]
        print(f"  共 {len(positions)} 檔")
        for pos in positions:
            print(
                f"    - {pos.code} | 數量={pos.quantity:,}股 | 均價={pos.price} | "
                f"現價={pos.last_price} | 未實現損益={pos.pnl:+,.0f} | {pos.cond.value}"
            )
            details = [
                d for d in api.list_position_detail(acc, detail_id=pos.id) if isinstance(d, sj.StockPositionDetail)
            ]
            for d in details:
                print(
                    f"        買入明細: [{d.date}] 數量={d.quantity}張 | 成本={d.price:,.0f} | "
                    f"手續費={d.fee:,.0f} | 損益={d.pnl:+,.0f} | 委託書號={d.dseq}"
                )

        print("\n=== 近期交割款 ===")
        settlements = [s for s in api.settlements(acc) if isinstance(s, sj.SettlementV1)]
        for s in settlements:
            print(f"  T+{s.T} ({s.date}): {s.amount:+,.0f}")
    finally:
        api.logout()


if __name__ == "__main__":
    main()
