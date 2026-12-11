#!/usr/bin/env python3
"""Writes tests/fixtures/profiles.json: capability and keyword answers of database-specs' own resolver.

The reference is `dbspecs show` (ADR-0001, decision 7): for every engine, the versions that have a keyword
list (the tested ones), the versions just after them and between series, and every capability range
boundary, this records what `show capability` and `show keywords` answer. tests/profiles.rs asks the library
the same questions.

Usage: scripts/update-profile-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
Runs itself inside that checkout's environment (`uv run`).
"""

import json
import os
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
specs_dir = Path(sys.argv[1] if len(sys.argv) > 1 else root.parent / "database-specs").resolve()

try:
    from dbspecs import keywords as kw
    from dbspecs.show import ShowError, resolve_capability, resolve_keywords
    from dbspecs.specs import Specs, parse_version
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])

WORD_STATUS = {"reserved": "reserved", "nonreserved": "nonreserved", "not a keyword": "not_keyword",
               "not reserved (nonreserved list unknown)": "not_reserved"}


def text(v: tuple) -> str:
    return ".".join(str(p) for p in v)


specs = Specs.load(specs_dir)
stored = kw.stored_files()
cases = []
for engine in sorted(specs.docs["engine"]):
    versions = set()
    for v in stored.get(engine, {}):
        major, minor, patch = parse_version(v)
        versions |= {(major, minor, patch), (major, minor, patch + 1), (major, minor + 1, 0), (major + 1, 0, 0)}
        if minor or patch:
            versions.add((major, 0, 0))
    for cap in specs.docs["capability"].values():
        for entry in cap["support"].get(engine, []):
            for bound in (entry.get("since"), entry.get("until")):
                if bound:
                    major, minor, patch = parse_version(bound)
                    versions.add((major, minor, patch))
                    if patch:
                        versions.add((major, minor, patch - 1))
    if versions:
        versions.add((min(versions)[0] - 1 if min(versions)[0] else 0, 0, 0))
    versions = versions or {(1, 0, 0)}

    # Words whose status differs between this engine's lists, plus a few fixed ones (case, non-keyword).
    statuses: dict[str, set] = {}
    for doc in stored.get(engine, {}).values():
        for w in set(doc["reserved"]) | set(doc.get("nonreserved", [])):
            statuses.setdefault(w, set())
    for w in statuses:
        for doc in stored.get(engine, {}).values():
            statuses[w].add("r" if w in doc["reserved"] else "n" if w in doc.get("nonreserved", []) else "-")
    words = sorted(w for w, s in statuses.items() if len(s) > 1)[:30] + ["select", "Rank", "xyzzy"]

    for v in sorted(versions):
        version = text(v)
        caps = {cap_id: resolve_capability(specs, cap_id, engine, version)["engines"][engine]["status"]
                for cap_id in sorted(specs.docs["capability"])}
        try:
            k = resolve_keywords(engine, version, None)
            keywords = {"version": k["data_version"], "exact": k["exact"]}
            word_status = {w: WORD_STATUS[resolve_keywords(engine, version, w)["word"]["status"]] for w in words}
        except ShowError:
            keywords = None
            word_status = {w: "unknown" for w in words}
        cases.append({"engine": engine, "version": version, "capabilities": caps, "keywords": keywords,
                      "words": word_status})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
dirty = subprocess.run(["git", "-C", str(specs_dir), "status", "--porcelain", "tooling", "keywords", "capabilities"],
                       capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "profiles.json"
out.parent.mkdir(parents=True, exist_ok=True)
lines = ",\n".join("  " + json.dumps(c, ensure_ascii=False) for c in cases)
source = f"database-specs {commit or '?'}{' (modified)' if dirty else ''} dbspecs show"
out.write_text(f'{{\n "source": {json.dumps(source)},\n "cases": [\n{lines}\n ]\n}}\n')
print(f"{len(cases)} cases -> {out.relative_to(root)}")
