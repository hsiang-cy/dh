"""Dahow 共用唯讀後端 CLI 入口：綁定本機埠號、輸出啟動 JSON 並啟動 uvicorn。"""

from __future__ import annotations

import argparse
import asyncio
import json
import logging
import os
import socket
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import uvicorn

from dahow_backend.app import create_app
from dahow_backend.config import BackendConfig

if TYPE_CHECKING:
    from collections.abc import Sequence


def _parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="dahow-backend",
        description="Dahow 共用唯讀 Shioaji 1.8.1 + SQLite + DuckDB 2.0+ 本機 HTTP+SSE 後端",
    )
    parser.add_argument("--host", default="127.0.0.1", help="本機綁定位址（預設 127.0.0.1，禁止 0.0.0.0）")
    parser.add_argument(
        "--port",
        type=int,
        default=int(os.environ.get("DAHOW_PORT", "0")),
        help="監聽埠號（預設 0 表示自動分配可用埠）",
    )
    parser.add_argument("--db-path", default="", help="SQLite 資料庫路徑（預設解析 ../flet/data/dahow.db）")
    parser.add_argument("--token", default=None, help="指定存取權杖（預設自動產生隨機 32-byte 權杖）")
    parser.add_argument("--dev-no-auth", action="store_true", help="本機開發模式：停用 X-Dahow-Token 驗證")
    parser.add_argument("--static-dir", default="", help="可選：託管編譯後 web-ui/dist 目錄以供同源載入")
    parser.add_argument("--log-level", default="warning", help="uvicorn 日誌層級（預設 warning，皆輸出至 stderr）")
    return parser.parse_args(argv)


def _bind_local_socket(host: str, port: int) -> socket.socket:
    family = socket.AF_INET6 if ":" in host else socket.AF_INET
    sock = socket.socket(family, socket.SOCK_STREAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((host, port))
    sock.listen(128)
    return sock


def _configure_stderr_logging(level_name: str) -> None:
    level = getattr(logging, level_name.upper(), logging.WARNING)
    logging.basicConfig(stream=sys.stderr, level=level, format="%(asctime)s %(levelname)s %(name)s: %(message)s")


def main(argv: Sequence[str] | None = None) -> None:
    """解析命令列參數、綁定本機通訊埠、輸出啟動 JSON 並啟動服務。"""
    args = _parse_args(argv)
    _configure_stderr_logging(str(args.log_level))

    cfg = BackendConfig(
        host=str(args.host),
        port=int(args.port),
        db_path=Path(args.db_path) if str(args.db_path).strip() else None,
        token=args.token,
        static_dir=Path(args.static_dir) if str(args.static_dir).strip() else None,
        dev_no_auth=bool(args.dev_no_auth),
    )
    cfg.validate()

    app = create_app(cfg)
    actual_token = str(app.state.token)

    sock = _bind_local_socket(cfg.host, cfg.port)
    bound_port = int(sock.getsockname()[1])

    # 將 uvicorn 日誌導向 stderr，確保 stdout 僅輸出單行乾淨的啟動 JSON 供桌面殼層解析
    log_config = {
        "version": 1,
        "disable_existing_loggers": False,
        "formatters": {
            "default": {"format": "%(levelname)s %(name)s: %(message)s"},
        },
        "handlers": {
            "stderr": {
                "class": "logging.StreamHandler",
                "formatter": "default",
                "stream": "ext://sys.stderr",
            },
        },
        "loggers": {
            "uvicorn": {"handlers": ["stderr"], "level": str(args.log_level).upper(), "propagate": False},
            "uvicorn.error": {"handlers": ["stderr"], "level": str(args.log_level).upper(), "propagate": False},
            "uvicorn.access": {"handlers": ["stderr"], "level": str(args.log_level).upper(), "propagate": False},
        },
    }

    uv_config = uvicorn.Config(
        app=app,
        host=cfg.host,
        port=bound_port,
        log_level=str(args.log_level).lower(),
        log_config=log_config,
    )
    server = uvicorn.Server(uv_config)

    async def _run() -> None:
        startup_json = json.dumps({"port": bound_port, "token": actual_token}, ensure_ascii=False)
        print(startup_json, flush=True)
        await server.serve(sockets=[sock])

    try:
        asyncio.run(_run())
    finally:
        sock.close()


if __name__ == "__main__":
    main()
