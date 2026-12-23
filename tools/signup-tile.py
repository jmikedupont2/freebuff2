#!/usr/bin/env python3
"""kant-tile/1 exec tile for the self-service sign-up page.

Serves publish/paste-tiles/signup/index.html. The page encrypts the sign-up
payload in the browser with AES-GCM and stores it in the kz_signup cookie,
keyed by the browser fingerprint and a sitekey. No network call is made.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = ROOT / "publish" / "paste-tiles" / "signup" / "index.html"


def respond(status: int, body: str, content_type: str = "text/html; charset=utf-8") -> None:
    json.dump(
        {"status": status, "content_type": content_type, "headers": {}, "body": body},
        sys.stdout,
    )
    sys.stdout.write("\n")


def main() -> int:
    try:
        json.load(sys.stdin)
    except Exception:
        pass
    try:
        html = PAGE.read_text(encoding="utf-8")
        respond(200, html)
    except Exception as exc:  # noqa: BLE001 - protocol says report, not crash
        respond(500, f"signup tile: {exc}", "text/plain; charset=utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
