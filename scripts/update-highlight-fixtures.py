#!/usr/bin/env python3
"""Writes tests/fixtures/highlight.json: the token classes of database-specs' reference (`dbspecs show highlight`,
`tooling/dbspecs/highlight.py` with the context rules of `context.py`).

Corpus: the highlight test scripts and every text of the lexer fixtures' corpus (syntax examples, split scripts).
Variants per engine: the oldest and newest version with a keyword list, every version where a lexical entry starts or
ends, and the newest version with each session setting the lexical spec refers to, each with the whole corpus; and
every other version with a keyword list in a highlight case's range, with the highlight scripts only. For each text and variant the fixture keeps a hash of the classified tokens
(`[{class, start, end}]`, byte offsets, no text); tests/highlight.rs computes the same hash from the library.

Usage: scripts/update-highlight-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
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
    from dbspecs.highlight import classify, offline_versions
    from dbspecs.lexer import lexer_for
    from dbspecs.specs import Specs, parse_version
    from dbspecs.syntax import lexical_for
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])


def digest(items: list, sql: str) -> str:
    answer = [{k: v for k, v in c.to_json(sql).items() if k != "text"} for c in items]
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
    yield from lex["statements"].get("client_commands", [])
    for q in list(lex["identifiers"]["quotes"]) + list(lex.get("strings", [])):
        yield from (e for e in q.get("escape", []) if isinstance(e, dict))


specs = Specs.load(specs_dir)
corpus: dict[str, set[str]] = {}
case_scripts: dict[str, set[str]] = {}
case_versions: dict[str, set[tuple]] = {}
for syn in specs.docs["syntax"].values():
    for ex in syn.get("examples", []):
        for engine in ex.get("engines", {}):
            if not syn["grammars"].get(engine, {}).get("lexical"):
                corpus.setdefault(engine, set()).add(ex["sql"])
for test in specs.docs["split"].values():
    for engine in test["engines"]:
        corpus.setdefault(engine, set()).add(test["script"])
for case in specs.docs["highlight"].values():
    for engine in case["engines"]:
        corpus.setdefault(engine, set()).add(case["script"])
        case_scripts.setdefault(engine, set()).add(case["script"])
        case_versions.setdefault(engine, set()).update(parse_version(v) for v in offline_versions(case, engine))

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
    runs = [(v, {}, corpus) for v in sorted(versions)] + [(tested[-1], {s: v}, corpus) for s, v in sorted(settings)]
    runs += [(v, {}, case_scripts) for v in sorted(case_versions.get(engine, set()) - versions)]
    for version, setting, texts in runs:
        lexer = lexer_for(specs, engine, text(version), setting)
        hashes = []
        for sql in sorted(texts.get(engine, ())):
            idx = sql_index.setdefault(sql, len(sql_index))
            hashes.append([idx, digest(classify(lexer, engine, text(version), sql, specs), sql)])
        variants.append({"engine": engine, "version": text(version), "settings": setting, "hashes": hashes})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
dirty = subprocess.run(["git", "-C", str(specs_dir), "status", "--porcelain", "tooling", "lexical", "context", "types",
                        "type-lists", "functions", "function-lists", "keywords", "syntax", "tests"],
                       capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "highlight.json"
sql_list = sorted(sql_index, key=sql_index.get)
body = {"source": f"database-specs {commit or '?'}{' (modified)' if dirty else ''} dbspecs show highlight",
        "hash": "sha256 of the canonical JSON [{class, start, end}] (no whitespace tokens), first 16 hex digits",
        "sql": sql_list, "variants": variants}
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
print(f"{len(sql_list)} texts, {len(variants)} variants, {sum(len(v['hashes']) for v in variants)} cases -> "
      f"{out.relative_to(root)}")
