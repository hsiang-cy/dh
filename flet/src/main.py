"""模擬環境快速連線測試腳本（唯讀模式）。"""

from __future__ import annotations

import os

import shioaji as sj


def main() -> None:
    """登入 Shioaji 模擬環境並查詢 2330 快照。"""
    api = sj.Shioaji(simulation=True)
    try:
        accounts = api.login(
            api_key=os.environ["SJ_API_KEY"],
            secret_key=os.environ["SJ_SEC_KEY"],
            subscribe_trade=False,
        )
        print("Login success!")
        print("Accounts:", accounts)
        print("Usage:", api.usage())

        contract = api.contracts.get("2330")
        if contract is not None:
            print("2330 Snapshot:", api.snapshots([contract]))
    finally:
        api.logout()
        print("Logout success!")


if __name__ == "__main__":
    main()
