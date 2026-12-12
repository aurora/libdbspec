#!/usr/bin/env python3
"""Writes tests/fixtures/queries.json: what database-specs' reference answers for queries and quoting (README,
"Queries and templates").

- queries: for every query variant, at its first version (and, for engines with tested versions, every tested
  version, where no variant is a gap), with no session settings and with each setting the lexical spec refers to:
  `dbspecs show query ID -e -v --param ... --json` (`rendered`, its SQL as an index into `sql`) for a few parameter sets (plain values, quote characters,
  backslashes, colons), and, for variants with a transform, the transformed rows of raw rows derived from the
  rules (every map key, equals / contains hits and misses, empty values, NULLs) plus raw rows that must fail.
- placeholders: specs.placeholders of texts around placeholders (quotes, comments, casts, ...) for every engine
  at its newest tested version, with each session setting; [start, end, name], offsets in bytes.
- quoting: quote_identifier / quote_literal of awkward values for every engine, at its tested versions and the
  bounds of its quote rules, with each session setting.

Usage: scripts/update-query-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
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
    from dbspecs.show import resolve_query
    from dbspecs.lexer import lexer_for
    from dbspecs.specs import (QuoteError, Specs, parse_version, placeholders, quote_identifier, quote_literal,
                               variant_for)
    from dbspecs.syntax import lexical_for
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])

AWKWARD = ["t", "with space", "a'b", "a''b", 'q"d', "b`t", "br]k", "back\\slash", "\\'", "s:x", "ümlaut", ""]
STRING_VALUES = ["t1", "x'y", "a\\b", "c:d", "e`f\"g]h"]
# Texts around placeholders: quotes, comments, operators with a colon, casts, slices, names after names. Every
# dialect lexes them its own way; the reference decides.
PLACEHOLDER_SQL = [
    "SELECT :a, :b_1 FROM t WHERE x = :a",
    "SELECT ':no', \"q:no\", `b:no`, [s:no] FROM t WHERE y = :yes",
    "SELECT 1 -- :no\n, 2 /* :no */, :yes",
    "SELECT x::int, @v := :yes, a[1:n], a[lo:hi], :yes2:no",
    "SELECT $$ :no $$, $t$ :no $t$, E'\\' :no', 'it''s :no', :yes",
    "SELECT /*! :yes */ 1, /*!99999 :no */ 2, N'n:no', X'ab', _utf8mb4'c:no'",
    "SELECT :1no, : no, ::, :_ok, :ü, x:y",
    "SELECT 'unterminated :no",
]


def text(v: tuple) -> str:
    return ".".join(str(p) for p in v)


def settings_of(lex: dict) -> list[dict]:
    found = set()
    quotes = list(lex["identifiers"]["quotes"]) + list(lex.get("strings", [])) + list(lex.get("comments", []))
    for q in quotes:
        conds = [q.get("when")] + [e.get("when") for e in q.get("escape", []) if isinstance(e, dict)]
        found |= {(c["setting"], c["value"]) for c in conds if c}
    return [{}] + [{s: v} for s, v in sorted(found)]


def bounds(entries) -> set:
    out = set()
    for e in entries:
        for key in ("since", "until"):
            if e.get(key):
                out.add(parse_version(e[key]))
    return out


def param_sets(q: dict) -> list[dict]:
    params = q.get("parameters", [])
    sets = []
    for value in STRING_VALUES:
        one = {}
        for p in params:
            one[p["name"]] = {"string": value, "integer": "7", "boolean": "1"}[p["type"]]
        sets.append(one)
    return sets


def raw_rows(var: dict, columns: dict) -> tuple[list[dict], list[list[dict]]]:
    """Raw rows the transform must accept, and raw row sets it must reject."""
    rules = var["transform"]
    cands: dict[str, list] = {}
    strict: set[str] = set()  # raw columns whose values must be valid (map, integer)
    for name, rule in rules.items():
        col = rule.get("column")
        if not col:
            continue
        c = cands.setdefault(col, [])
        if "map" in rule:
            c += list(rule["map"])
            strict.add(col)
        elif "equals" in rule:
            c += [rule["equals"], rule["equals"] + "x", None]
        elif "contains" in rule:
            w = rule["contains"]
            c += [w, f"a {w}\tb", f"{w}x", "", None]
        elif rule.get("empty_as_null"):
            c += ["", "v", None]
        elif columns[name] == "integer":
            c += ["42", "-3", "+0", None]
            strict.add(col)
        else:
            c += ["v1", "", None]
    for e in var.get("extra_columns", []):
        cands.setdefault(e["column"], []).extend(["xv", None])
    for col in strict:  # only values every rule on the column accepts
        maps = [set(r["map"]) for r in rules.values() if r.get("column") == col and "map" in r]
        ints = any(r.get("column") == col and columns[n] == "integer" and len(r) == 1 for n, r in rules.items())
        keep = lambda v: (all(v in m for m in maps)) and (  # noqa: E731
            not ints or v is None or v.lstrip("+-").isdigit())
        cands[col] = [v for v in cands[col] if keep(v)] or ["0"]
    n = max((len(c) for c in cands.values()), default=1)
    good = [{col: c[i % len(c)] for col, c in cands.items()} for i in range(max(n, 2))]
    bad = []
    base = good[0]
    for name, rule in rules.items():
        col = rule.get("column")
        if not col:
            continue
        if "map" in rule:
            bad.append([base | {col: "not-in-map-value"}])
            bad.append([base | {col: None}])
        elif columns[name] == "integer" and len(rule) == 1:
            bad.append([base | {col: "12a"}])
    if base:
        missing = sorted(base)[0]
        bad.append([{k: v for k, v in base.items() if k != missing}])
    return good, bad


def outcome(fn):
    try:
        return fn()
    except (QuoteError, KeyError, ValueError):
        return {"error": True}


specs = Specs.load(specs_dir)
stored = kw.stored_files()
sql_index: dict[str, int] = {}  # rendered SQL texts, stored once
queries = []
for q_id, q in sorted(specs.docs["query"].items()):
    columns = {c["name"]: c["type"] for c in q["result"]["columns"]}
    for engine in sorted({v["engine"] for v in q["variants"]}):
        lex = lexical_for(specs, engine)
        versions = {parse_version(v["since"]) if v.get("since") else (0, 0, 0)
                    for v in q["variants"] if v["engine"] == engine}
        versions |= {parse_version(v) for v in stored.get(engine, {})}
        for version in sorted(versions):
            var = variant_for(q, engine, text(version))
            if var is None:
                queries.append({"query": q_id, "engine": engine, "version": text(version), "no_variant": True})
                continue
            for setting in settings_of(lex) if var.get("inline_parameters") else [{}]:
                for params in param_sets(q):
                    case = {"query": q_id, "engine": engine, "version": text(version), "settings": setting,
                            "params": params}
                    res = resolve_query(specs, q_id, engine, text(version), params, None, setting)
                    rendered = res["variant"]["rendered"]
                    if "error" not in rendered:
                        rendered = rendered | {"sql": sql_index.setdefault(rendered["sql"], len(sql_index))}
                    case["rendered"] = rendered
                    queries.append(case)
            if var.get("transform"):
                params = param_sets(q)[0]
                good, bad = raw_rows(var, columns)
                for rows in [good] + bad:
                    res = resolve_query(specs, q_id, engine, text(version), params, rows, {})
                    got = res["variant"]["rows"]
                    queries.append({"query": q_id, "engine": engine, "version": text(version), "settings": {},
                                    "params": params, "raw_rows": rows,
                                    "rows": {"error": True} if isinstance(got, dict) else got})

found = []
for engine in sorted(specs.docs["engine"]):
    lex = lexical_for(specs, engine)
    tested = sorted(parse_version(v) for v in stored.get(engine, {})) or [(1, 0, 0)]
    for setting in settings_of(lex):
        lexer = lexer_for(specs, engine, text(tested[-1]), setting)
        hits = [[[len(sql[:a].encode()), len(sql[:b].encode()), name] for a, b, name in placeholders(lexer, sql)]
                for sql in PLACEHOLDER_SQL]
        found.append({"engine": engine, "version": text(tested[-1]), "settings": setting, "placeholders": hits})

quoting = []
for engine in sorted(specs.docs["engine"]):
    lex = lexical_for(specs, engine)
    tested = {parse_version(v) for v in stored.get(engine, {})} or {(1, 0, 0)}
    quotes = list(lex["identifiers"]["quotes"]) + list(lex.get("strings", []))
    for version in sorted(tested | bounds(quotes)):
        for setting in settings_of(lex):
            idents = [outcome(lambda: quote_identifier(lex, v, version, setting)) for v in AWKWARD]
            strings = [outcome(lambda: quote_literal(lex, v, version, setting)) for v in AWKWARD]
            quoting.append({"engine": engine, "version": text(version), "settings": setting,
                            "identifiers": idents, "strings": strings})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
dirty = subprocess.run(["git", "-C", str(specs_dir), "status", "--porcelain", "tooling", "lexical", "queries"],
                       capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "queries.json"
body = {"source": f"database-specs {commit or '?'}{' (modified)' if dirty else ''} dbspecs show query / specs.py",
        "sql": sorted(sql_index, key=sql_index.get), "values": AWKWARD, "queries": queries, "quoting": quoting,
        "placeholder_sql": PLACEHOLDER_SQL, "placeholders": found}
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
print(f"{len(queries)} query cases, {len(quoting)} quoting variants x {len(AWKWARD)} values -> "
      f"{out.relative_to(root)}")
