#!/usr/bin/env python3
"""Writes tests/fixtures/lexer.json: what database-specs' reference lexer and splitter answer.

Corpus: every syntax example (for each engine it names; not the embedded languages) and every split test script.
Variants per engine: the oldest and newest version with a keyword list (the tested range), every version where a
lexical entry starts or ends, and the newest version with each session setting the lexical spec refers to. For each
SQL text and variant the fixture keeps a hash of `dbspecs show tokens` and `show split`, without and with
whole_executable_comments (without the text fields);
tests/lexer.rs computes the same hash from the library.

Usage: scripts/update-lexer-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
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
    from dbspecs.lexer import lexer_for, split
    from dbspecs.specs import Specs, parse_version
    from dbspecs.syntax import lexical_for
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])


def digest(sql: str, lexer) -> str:
    strip = lambda d: {k: v for k, v in d.items() if k != "text"}  # noqa: E731
    answer = {"tokens": [strip(t.to_json(sql)) for t in lexer.tokens(sql)],
              "units": [strip(u.to_json(sql)) for u in split(lexer, sql)],
              "whole": [strip(u.to_json(sql)) for u in split(lexer, sql, whole_executable_comments=True)]}
    canonical = json.dumps(answer, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(canonical.encode()).hexdigest()[:16]


def text(v: tuple) -> str:
    return ".".join(str(p) for p in v)


def entries(lex: dict):
    """Every versioned or conditional entry of a lexical spec."""
    yield from lex["identifiers"]["quotes"]
    for key in ("strings", "comments", "numbers", "parameters"):
        yield from lex.get(key, [])
    yield from lex["statements"].get("blocks", [])
    for q in list(lex["identifiers"]["quotes"]) + list(lex.get("strings", [])):
        yield from (e for e in q.get("escape", []) if isinstance(e, dict))


specs = Specs.load(specs_dir)
corpus: dict[str, set[str]] = {}
for syn in specs.docs["syntax"].values():
    for ex in syn.get("examples", []):
        for engine in ex.get("engines", {}):
            if not syn["grammars"].get(engine, {}).get("lexical"):
                corpus.setdefault(engine, set()).add(ex["sql"])
for test in specs.docs["split"].values():
    for engine in test["engines"]:
        corpus.setdefault(engine, set()).add(test["script"])

sql_index: dict[str, int] = {}
variants = []
stored = kw.stored_files()
for engine in sorted(specs.docs["engine"]):
    lex = lexical_for(specs, engine)
    tested = sorted(parse_version(v) for v in stored.get(engine, {})) or [(1, 0, 0)]
    versions = {tested[0], tested[-1]}
    settings = set()
    for e in entries(lex):
        for bound in (e.get("since"), e.get("until")):
            if bound:
                versions.add(parse_version(bound))
        if e.get("when"):
            settings.add((e["when"]["setting"], e["when"]["value"]))
    runs = [(v, {}) for v in sorted(versions)] + [(tested[-1], {s: v}) for s, v in sorted(settings)]
    for version, setting in runs:
        lexer = lexer_for(specs, engine, text(version), setting)
        hashes = []
        for sql in sorted(corpus.get(engine, ())):
            idx = sql_index.setdefault(sql, len(sql_index))
            hashes.append([idx, digest(sql, lexer)])
        variants.append({"engine": engine, "version": text(version), "settings": setting, "hashes": hashes})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
dirty = subprocess.run(["git", "-C", str(specs_dir), "status", "--porcelain", "tooling", "lexical", "syntax", "tests"],
                       capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "lexer.json"
sql_list = sorted(sql_index, key=sql_index.get)
body = {"source": f"database-specs {commit or '?'}{' (modified)' if dirty else ''} dbspecs show tokens / split",
        "hash": "sha256 of the canonical JSON {tokens, units, whole} without text fields, first 16 hex digits",
        "sql": sql_list, "variants": variants}
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
print(f"{len(sql_list)} texts, {len(variants)} variants, {sum(len(v['hashes']) for v in variants)} cases -> "
      f"{out.relative_to(root)}")
