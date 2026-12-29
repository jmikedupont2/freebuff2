#!/usr/bin/env python3
"""Dedupe the Nora cargo registry storage.

Default mode is a dry run: it reports how many extra crate versions would be
moved and writes a JSON report. Nothing is deleted. Use --apply to move the
extra versions into a dated backup directory under the storage root, so the
Nora registry stops serving them but they can be restored.

Examples:
  python3 tools/dedupe-nora-crates.py
  python3 tools/dedupe-nora-crates.py --storage /mnt/data1/nora/storage
  python3 tools/dedupe-nora-crates.py --apply
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path


def parse_version(name: str) -> tuple:
    parts = []
    for token in name.split("."):
        num = ""
        for ch in token:
            if ch.isdigit():
                num += ch
            else:
                break
        parts.append(int(num) if num else 0)
    while len(parts) < 3:
        parts.append(0)
    return tuple(parts[:3])


def scan(storage: Path) -> dict:
    cargo = storage / "cargo"
    crates = {}
    if cargo.is_dir():
        for crate_dir in sorted(cargo.iterdir()):
            if not crate_dir.is_dir():
                continue
            versions = sorted(
                (p for p in crate_dir.iterdir() if p.is_dir()),
                key=lambda p: parse_version(p.name),
            )
            if len(versions) > 1:
                crates[crate_dir.name] = {
                    "keep": versions[-1].name,
                    "remove": [p.name for p in versions[:-1]],
                    "all": [p.name for p in versions],
                }
    total_extra = sum(len(v["remove"]) for v in crates.values())
    return {
        "storage": str(storage),
        "crates_total": (sum(1 for p in cargo.iterdir() if p.is_dir())
                         if cargo.is_dir() else 0),
        "crates_with_duplicates": len(crates),
        "extra_versions": total_extra,
        "crates": crates,
    }


def apply_dedupe(storage: Path, report: dict) -> dict:
    cargo = storage / "cargo"
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    backup = storage / f".dedupe-backup-{stamp}"
    backup.mkdir(parents=True, exist_ok=True)
    moved = []
    for crate_name, info in report["crates"].items():
        for version in info["remove"]:
            src = cargo / crate_name / version
            dst = backup / crate_name / version
            dst.parent.mkdir(parents=True, exist_ok=True)
            if src.exists():
                shutil.move(str(src), str(dst))
                moved.append(f"{crate_name}/{version}")
    # Remove empty crate dirs left behind.
    for crate_name in report["crates"]:
        crate_dir = cargo / crate_name
        if crate_dir.is_dir() and not any(crate_dir.iterdir()):
            crate_dir.rmdir()
    report["applied"] = True
    report["backup_dir"] = str(backup)
    report["moved"] = moved
    report["moved_count"] = len(moved)
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description="Dedupe Nora cargo registry storage")
    parser.add_argument("--storage", default="/mnt/data1/nora/storage",
                        help="Nora storage root")
    parser.add_argument("--report", default="/tmp/nora-dedupe-report.json",
                        help="Where to write the JSON report")
    parser.add_argument("--apply", action="store_true",
                        help="Move extra versions into a dated backup directory")
    args = parser.parse_args()

    storage = Path(args.storage)
    if not storage.is_dir():
        print(f"storage not found: {storage}", file=sys.stderr)
        return 2

    report = scan(storage)
    report["applied"] = False
    report["backup_dir"] = None
    report["moved"] = []
    report["moved_count"] = 0
    report["generated_at"] = datetime.now(timezone.utc).isoformat()

    if args.apply:
        # Require write access.
        if not os.access(storage, os.W_OK):
            print(f"no write access to {storage}; run as the nora user or with sudo",
                  file=sys.stderr)
            return 3
        report = apply_dedupe(storage, report)

    out = Path(args.report)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    print(f"crates: {report['crates_total']}")
    print(f"crates with duplicate versions: {report['crates_with_duplicates']}")
    print(f"extra versions: {report['extra_versions']}")
    if args.apply:
        print(f"moved: {report['moved_count']} -> {report['backup_dir']}")
    else:
        print("dry run: nothing moved (use --apply)")
    print(f"report: {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
