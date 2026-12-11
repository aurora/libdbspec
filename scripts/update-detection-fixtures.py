#!/usr/bin/env python3
"""Writes tests/fixtures/detection.json from database-specs' test results.

`dbspecs test` records, per target and protocol, what the server answered to every detection query
(`<protocol>.detection` results with `texts`). Those real answers plus the server's engine and version are
the cases tests/detection.rs replays against the library.

Usage: scripts/update-detection-fixtures.py [path to a database-specs checkout with dist/verification/]
(default: ../database-specs). Run `uv run dbspecs test --extended` there first to cover every target.
"""

import json
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
specs = Path(sys.argv[1] if len(sys.argv) > 1 else root.parent / "database-specs").resolve()
verification = specs / "dist" / "verification"
if not verification.is_dir():
    sys.exit(f"{verification} not found: run `uv run dbspecs test` in {specs} first")


def three_parts(version: str) -> str:
    parts = [int(p) for p in version.split(".")[:3]]
    return ".".join(str(p) for p in parts + [0] * (3 - len(parts)))


cases, problems = [], []
for path in sorted(verification.glob("*.json")):
    data = json.loads(path.read_text())
    found = False
    for result in data["results"]:
        if result.get("kind") != "ident" or not result["id"].endswith(".detection"):
            continue
        found = True
        if result["outcome"] != "pass":
            problems.append(f"{data['target']}: {result['id']} did not pass in database-specs")
        elif "texts" not in result:
            problems.append(f"{data['target']}: {result['id']} has no texts (results older than the recording)")
        else:
            cases.append({
                "target": data["target"],
                "protocol": result["id"].removesuffix(".detection"),
                "texts": result["texts"],
                "engine": data["engine"],
                "version": three_parts(result["version"]),
            })
    if not found:
        problems.append(f"{data['target']}: no detection results")
if problems:
    sys.exit("cannot write fixtures:\n  " + "\n  ".join(problems))

commit = subprocess.run(["git", "-C", str(specs), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "detection.json"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps({
    "source": f"database-specs {commit or '?'} dist/verification (dbspecs test)",
    "cases": cases,
}, indent=1, ensure_ascii=False) + "\n")
print(f"{len(cases)} cases -> {out.relative_to(root)}")
