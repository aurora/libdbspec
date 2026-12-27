#!/usr/bin/env python3
"""Writes tests/fixtures/completion.json: what database-specs' reference answers at a cursor (`dbspecs show complete`,
`tooling/dbspecs/completion.py`), and the function and type lists it takes candidates from (`show functions` / `show
types`).

Cursors: every case of tests/completion at every position of its statement, and for a sample of the other statements
(syntax examples, split and highlight scripts) a few positions each, cut behind the cursor or not. Versions per engine:
the newest tested one for all, the oldest for the completion cases. For each cursor the fixture keeps a hash of the
answer (byte offsets), for each version one of its functions and types. Left out, because the bundle has them only as the
newest version has them (BUNDLE-FORMAT.md, "functions"): documentation links, the kinds in older versions, functions
that became internal or stopped being so (`skip`), the signatures of internal functions; signatures are compared in any
order. tests/completion.rs computes the same from the library.

Usage: scripts/update-completion-fixtures.py [path to a database-specs checkout] (default: ../database-specs).
Runs itself inside that checkout's environment (`uv run`), one process per engine and part.
"""

import hashlib
import json
import os
import random
import subprocess
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

root = Path(__file__).resolve().parent.parent
specs_dir = Path(sys.argv[1] if len(sys.argv) > 1 else root.parent / "database-specs").resolve()

try:
    from dbspecs import keywords as kw
    from dbspecs.completion import CURSOR, complete, public
    from dbspecs.functions import resolve_list
    from dbspecs.show import resolve_functions, resolve_types
    from dbspecs.specs import Specs, parse_version
except ImportError:
    os.execvp("uv", ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()),
                     str(specs_dir)])

PARTS = 3  # processes per engine
SAMPLE = 400  # other statements per engine


def canonical(value) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def digest(value) -> str:
    return hashlib.sha256(canonical(value).encode()).hexdigest()[:16]


def by_text(signatures: list) -> list:
    return sorted(signatures, key=canonical)


def cursors(specs, engine: str) -> tuple[list, list]:
    """(text, offsets) of the completion cases and of the other statements."""
    rnd = random.Random(engine)
    cases, others = {}, set()
    for doc in specs.docs["completion"].values():
        if engine in doc["engines"]:
            for case in doc["cases"]:
                sql = case["sql"].replace(case.get("cursor", CURSOR), "", 1)
                cases[sql] = list(range(len(sql) + 1))
    for syn in specs.docs["syntax"].values():
        if not syn["grammars"].get(engine, {}).get("lexical"):
            others |= {ex["sql"] for ex in syn.get("examples", []) if engine in ex.get("engines", {})}
    for kind in ("split", "highlight"):
        others |= {d["script"] for d in specs.docs[kind].values() if engine in d["engines"]}
    sample = rnd.sample(sorted(s for s in others if len(s) < 1500), min(SAMPLE, len(others) // 2))
    more = []
    for sql in sample:
        more.append((sql, sorted(rnd.sample(range(len(sql) + 1), min(4, len(sql) + 1)))))
        cut = rnd.randrange(len(sql) + 1)
        more.append((sql[:cut], [cut]))
    return sorted(cases.items()), more


def run(job: tuple) -> tuple:
    """The answers of one part of an engine's cursors: [text, byte offset, hash] per version."""
    engine, part = job
    specs = Specs.load(specs_dir)
    tested = sorted(kw.stored_files().get(engine, {"1.0.0": 0}), key=parse_version)
    cases, more = cursors(specs, engine)
    out = {}
    for version, texts in ((tested[-1], cases + more), (tested[0], cases)):
        version = ".".join(map(str, parse_version(version)))
        internal = {f["name"].upper() for f in (resolve_list(specs, engine, version) or {"functions": []})["functions"]
                    if f.get("internal")}
        rows = out.setdefault(version, [])
        for sql, offsets in texts[part::PARTS]:
            for offset in offsets:
                answer = public(complete(specs, engine, version, sql, offset), sql)
                signature = answer["signature"]
                if signature and "signatures" in signature:
                    if signature["function"].upper() in internal:
                        del signature["signatures"]
                    else:
                        signature["signatures"] = by_text(signature["signatures"])
                rows.append([sql, len(sql[:offset].encode()), digest(answer)])
    lists = {}
    stored = {}
    for doc in specs.docs["functionlist"].values():
        if doc["engine"] == engine:
            stored[parse_version(doc["version"])] = {f["name"]: f for f in doc["functions"]}

    def latest(name: str) -> dict:
        return next(stored[v][name] for v in sorted(stored, reverse=True) if name in stored[v])

    if part == 0:
        for version in dict.fromkeys((tested[0], tested[len(tested) // 2], tested[-1])):
            version = ".".join(map(str, parse_version(version)))
            functions = resolve_functions(specs, engine, version, None)["functions"]
            skip = [f["name"] for f in functions if not f.get("construct")
                    and bool(f.get("internal")) != bool(latest(f["name"]).get("internal"))]
            functions = [f for f in functions if f["name"] not in skip]
            for f in functions:
                f.pop("docs", None)
                f.pop("kinds")
                f["signatures"] = [] if f.get("internal") else by_text(f["signatures"])
            types = resolve_types(specs, engine, version, None)["types"]
            for s in (s for t in types for s in t["spellings"]):
                if not s.get("strict", True):  # false, or not there before the engine had STRICT tables
                    del s["strict"]
            lists[version] = [digest(functions), digest(types), skip, len(types)]
    return engine, out, lists


if __name__ == "__main__":
    engines = sorted(Specs.load(specs_dir).docs["engine"])
    jobs = [(e, p) for e in engines for p in range(PARTS)]
    sql_index: dict[str, int] = {}
    variants: dict[tuple, list] = {}
    catalogs = []
    with ProcessPoolExecutor(max_workers=max(1, min(8, (os.cpu_count() or 2) // 2))) as pool:
        for engine, out, lists in pool.map(run, jobs):
            for version, rows in out.items():
                variants.setdefault((engine, version), []).extend(
                    [sql_index.setdefault(sql, len(sql_index)), offset, h] for sql, offset, h in rows)
            catalogs += [{"engine": engine, "version": v, "functions": f, "types": t, "skip": n, "type_count": m}
                         for v, (f, t, n, m) in lists.items()]
    commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"], capture_output=True,
                            text=True).stdout.strip()
    body = {"source": f"database-specs {commit or '?'} dbspecs show complete / functions / types",
            "hash": "sha256 of the canonical JSON, first 16 hex digits", "sql": list(sql_index),
            "variants": [{"engine": e, "version": v, "cases": rows} for (e, v), rows in variants.items()],
            "catalogs": catalogs}
    out_file = root / "tests" / "fixtures" / "completion.json"
    out_file.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
    print(f"{len(sql_index)} texts, {sum(len(v) for v in variants.values())} cursors, {len(catalogs)} catalogues -> "
          f"{out_file.relative_to(root)}")
