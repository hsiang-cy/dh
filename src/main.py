import os
import shioaji as sj


def main():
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
        print("2330 Snapshot:", api.snapshots([contract]))
    finally:
        api.logout()
        print("Logout success!")


if __name__ == "__main__":
    main()
