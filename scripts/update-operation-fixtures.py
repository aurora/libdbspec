#!/usr/bin/env python3
"""Writes tests/fixtures/operations.json: what database-specs' reference renders for client operations (README,
"Queries and templates", "Operations").

For every operation and engine with an implementation, at the bounds of its implementations and the engine's tested
versions, with no session settings and with each setting the lexical spec refers to:
`dbspecs show operation ID -e -v --param ... --json` (`rendered`), stored per case as `renders`: [index into
`params`, the statements as indexes into `sql` or null for an error], for parameter sets derived from the declared kinds: every parameter set (awkward identifier and string values,
booleans true), booleans false, optional parameters empty, a required one missing, an unknown name, a boolean or
integer the kind cannot take. Versions without an available implementation are recorded as `no_variant`.

Usage: scripts/update-operation-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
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
    from dbspecs.show import resolve_operation
    from dbspecs.specs import Specs, implementation_for, parse_version
    from dbspecs.syntax import lexical_for
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])

# Per kind, values cycled over the parameter sets: plain, quote characters, backslashes, qualified names.
VALUES = {
    "identifier": ["t", "a`b", 'q"d', "br]k", "back\\slash"],
    "qualified-identifier": ["t", "s.t", "a`b.c", 'q"d.x', "br]k"],
    "string-literal": ["v", "x'y", "a\\b", "c:d", "\\'"],
    "integer": ["7", "-1", "+42", "007", "0"],
    "sql-fragment": ["INT NOT NULL", "VARCHAR(10) DEFAULT 'a''b'", "x + 1", "id, name", "1"],
}
QUOTED = {"identifier", "qualified-identifier", "string-literal"}


def text(v: tuple) -> str:
    return ".".join(str(p) for p in v)


def settings_of(lex: dict) -> list[dict]:
    found = set()
    quotes = list(lex["identifiers"]["quotes"]) + list(lex.get("strings", []))
    for q in quotes:
        conds = [q.get("when")] + [e.get("when") for e in q.get("escape", []) if isinstance(e, dict)]
        found |= {(c["setting"], c["value"]) for c in conds if c}
    return [{}] + [{s: v} for s, v in sorted(found)]


def param_sets(op: dict, impl: dict) -> list[dict]:
    params = op["parameters"]
    kinds = {p["name"]: p["kind"] for p in params}
    sets = []
    for i in range(len(VALUES["identifier"])):
        sets.append({p["name"]: "true" if p["kind"] == "boolean" else VALUES[p["kind"]][i] for p in params})
    if "boolean" in kinds.values():
        sets.append(sets[0] | {n: "false" for n, k in kinds.items() if k == "boolean"})
        sets.append(sets[0] | {next(n for n, k in kinds.items() if k == "boolean"): "yes"})
    required = set(impl.get("requires", []))
    sets.append({n: v if n in required else "" for n, v in sets[0].items() if kinds[n] != "boolean"})
    if required:
        sets.append({n: v for n, v in sets[0].items() if n != sorted(required)[0]})
    if "integer" in kinds.values():
        sets.append(sets[0] | {next(n for n, k in kinds.items() if k == "integer"): "1;x"})
    sets.append(sets[0] | {"no_such_parameter": "x"})
    return sets


specs = Specs.load(specs_dir)
stored = kw.stored_files()
sql_index: dict[str, int] = {}  # rendered statements, stored once
param_index: dict[str, int] = {}  # parameter sets (JSON), stored once
cases = []
for op_id, op in sorted(specs.docs["operation"].items()):
    quoted = any(p["kind"] in QUOTED for p in op["parameters"])
    for engine, impls in sorted(op["implementations"].items()):
        if engine not in specs.docs["engine"]:
            continue
        lex = lexical_for(specs, engine)
        versions = {(0, 0, 0)} | {parse_version(i[k]) for i in impls for k in ("since", "until") if i.get(k)}
        versions |= {parse_version(v) for v in stored.get(engine, {})}
        for version in sorted(versions):
            impl = implementation_for(op, engine, text(version))
            if impl is None:
                cases.append({"operation": op_id, "engine": engine, "version": text(version), "no_variant": True})
                continue
            for setting in settings_of(lex) if quoted else [{}]:
                renders = []
                for params in param_sets(op, impl):
                    rendered = resolve_operation(specs, op_id, engine, text(version), params, setting)["rendered"]
                    key = json.dumps(params, sort_keys=True, ensure_ascii=False)
                    renders.append([param_index.setdefault(key, len(param_index)),
                                    None if "error" in rendered else
                                    [sql_index.setdefault(s, len(sql_index)) for s in rendered["statements"]]])
                cases.append({"operation": op_id, "engine": engine, "version": text(version), "settings": setting,
                              "renders": renders})

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"],
                        capture_output=True, text=True).stdout.strip()
dirty = subprocess.run(["git", "-C", str(specs_dir), "status", "--porcelain", "tooling", "lexical", "operations"],
                       capture_output=True, text=True).stdout.strip()
out = root / "tests" / "fixtures" / "operations.json"
body = {"source": f"database-specs {commit or '?'}{' (modified)' if dirty else ''} dbspecs show operation",
        "sql": sorted(sql_index, key=sql_index.get),
        "params": [json.loads(k) for k in sorted(param_index, key=param_index.get)], "operations": cases}
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
renders = [r for c in cases for r in c.get("renders", [])]
print(f"{len(renders)} renderings ({sum(r[1] is None for r in renders)} errors), "
      f"{sum('no_variant' in c for c in cases)} versions without implementation, {len(sql_index)} statements, "
      f"{len(param_index)} parameter sets -> {out.relative_to(root)}")
