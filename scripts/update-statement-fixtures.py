#!/usr/bin/env python3
"""Writes tests/fixtures/statements.json: how database-specs' reference classifies statements (`dbspecs show statement`,
`tooling/dbspecs/statements.py`, `classify_unit`).

Corpus: every case of tests/statements, those cases cut after a few words, in parentheses and behind a WITH clause,
every syntax example (for each engine it names; not the embedded languages) and every unit of the split test scripts.
Versions per engine: the oldest and newest tested one and every boundary of the rules. For each text and version the
fixture keeps a hash of the answer (byte offsets, facts); tests/statements.rs computes the same from the library.

Usage: scripts/update-statement-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
Runs itself inside that checkout's environment (`uv run`).
"""

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
specs_dir = Path(sys.argv[1] if len(sys.argv) > 1 else root.parent / "database-specs").resolve()

try:
    from dbspecs import keywords as kw
    from dbspecs.lexer import TRIVIA, lexer_for, split
    from dbspecs.specs import Specs, parse_version
    from dbspecs.statements import classify_unit
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])


def digest(sql: str, parts: list[dict]) -> str:
    offset = lambda i: len(sql[:i].encode())  # noqa: E731
    answer = [{"start": offset(p["start"]), "end": offset(p["end"]),
               "statement": p["statement"] and {**p["statement"], "start": offset(p["statement"]["start"])}}
              for p in parts]
    canonical = json.dumps(answer, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(canonical.encode()).hexdigest()[:16]


specs = Specs.load(specs_dir)
stored = kw.stored_files()
newest = {e: max(stored.get(e, {"1.0.0": 0}), key=parse_version) for e in specs.docs["engine"]}
corpus: dict[str, set[str]] = {}
for doc in specs.docs["statements-test"].values():
    for engine in doc["engines"]:
        texts = corpus.setdefault(engine, set())
        lexer = lexer_for(specs, engine, newest[engine], {})
        for case in doc["cases"]:
            sql = case["sql"]
            texts |= {sql, f"({sql})", f"/* c */ ;; {sql};", f"WITH x (a) AS (SELECT 1), y AS (SELECT 2) {sql}"}
            toks = [t for t in lexer.tokens(sql) if t.kind not in TRIVIA]
            texts |= {sql[:toks[n - 1].end] for n in (1, 2, 3) if n < len(toks)}
for syn in specs.docs["syntax"].values():
    for ex in syn.get("examples", []):
        for engine in ex.get("engines", {}):
            if not syn["grammars"].get(engine, {}).get("lexical"):
                corpus.setdefault(engine, set()).add(ex["sql"])
for test in specs.docs["split"].values():
    for engine in test["engines"]:
        for unit in split(lexer_for(specs, engine, newest[engine], {}), test["script"]):
            corpus.setdefault(engine, set()).add(test["script"][unit.start:unit.end])

sql_index: dict[str, int] = {}
variants = []
for doc in sorted(specs.docs["statements"].values(), key=lambda d: d["engine"]):
    engine = doc["engine"]
    versions = {min(map(parse_version, stored.get(engine, {"1.0.0": 0}))), parse_version(newest[engine])}
    versions |= {parse_version(r[k]) for r in doc["rules"] for k in ("since", "until") if r.get(k)}
    for v in sorted(versions):
        version = ".".join(map(str, v))
        hashes = [[sql_index.setdefault(sql, len(sql_index)), digest(sql, classify_unit(specs, engine, version, sql))]
                  for sql in sorted(corpus.get(engine, ()))]
        variants.append({"engine": engine, "version": version, "hashes": hashes})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"], capture_output=True,
                        text=True).stdout.strip()
out = root / "tests" / "fixtures" / "statements.json"
body = {"source": f"database-specs {commit or '?'} dbspecs show statement",
        "hash": "sha256 of the canonical JSON of the classified statements, first 16 hex digits",
        "sql": list(sql_index), "variants": variants}
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
print(f"{len(sql_index)} texts, {len(variants)} variants, {sum(len(v['hashes']) for v in variants)} cases -> "
      f"{out.relative_to(root)}")
