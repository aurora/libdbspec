#!/usr/bin/env python3
"""Writes tests/fixtures/errors.json: where database-specs' reference locates server errors and how it classes them
(`dbspecs show errors`, `tooling/dbspecs/errors.py` and `errorcodes.py`).

Inputs:
- errors real servers sent (tests/fixtures/server-errors.json: statement, code, message, position, line, versions).
  `--sent FILE` refreshes that file from the `dist/fixtures.json` of a database-specs checkout where `dbspecs test`
  has run; a clean checkout has none, so they are kept here;
- messages made from the patterns of the location rules with texts of the statement (the rest from a token on, cut or
  not, a token, a name, in another case), right and wrong lines, and every character position;
- for the classes: the codes of every rule and a sample of the version's code list, without a message.

The answers always come from the reference at the given checkout. tests/errors.rs asks the library the same.

Usage: scripts/update-error-fixtures.py [path to a database-specs checkout] [--sent FILE]
(default: ../database-specs). Runs itself inside that checkout's environment (`uv run`).
"""

import argparse
import json
import os
import re
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser()
parser.add_argument("specs", nargs="?", default=str(root.parent / "database-specs"))
parser.add_argument("--sent")
args = parser.parse_args()
specs_dir = Path(args.specs).resolve()

try:
    from dbspecs import keywords as kw
    from dbspecs.errorcodes import class_rules, classify, resolve_list
    from dbspecs.errors import _name_runs, SKIP, locate, rules_for, to_bytes
    from dbspecs.lexer import lexer_for
    from dbspecs.specs import Specs, parse_version
except ImportError:
    cmd = ["uv", "run", "--directory", str(specs_dir), "python", str(Path(__file__).resolve()), str(specs_dir)]
    os.execvp("uv", cmd + (["--sent", str(Path(args.sent).resolve())] if args.sent else []))

sent_file = root / "tests" / "fixtures" / "server-errors.json"
FIELDS = ("position", "line", "severity")


def refresh(path: str) -> None:
    """The errors servers sent, one entry per engine and distinct error with the versions that sent it."""
    fixtures = json.loads(Path(path).read_text())
    found: dict[str, dict] = {}
    groups = [(d, c) for d in fixtures["errors"] for c in d["cases"]]
    groups += [(d, c) for d in fixtures["error_classes"] for c in d["scenarios"]]
    for doc, case in groups:
        for s in case["sent"]:
            engine = s.get("engine") or doc["engines"][0]
            fields = {k: s[k] for k in FIELDS if s.get(k) is not None}
            fields.update({k: v for k, v in (s.get("fields") or {}).items() if k in FIELDS and v is not None})
            entry = {"engine": engine, "sql": case.get("sql"), "settings": case.get("settings") or {},
                     "code": s.get("code"), "message": s.get("message"), **fields}
            key = json.dumps(entry, sort_keys=True)
            found.setdefault(key, {**entry, "versions": []})["versions"].append(s["version"])
    errors = []
    for key in sorted(found):
        e = found[key]
        e["versions"] = sorted(set(e["versions"]), key=parse_version)
        errors.append(e)
    if not errors:
        raise SystemExit(f"{path} has no errors sent by servers: run `dbspecs test` and `dbspecs build` there")
    sent_file.write_text("[\n" + ",\n".join(json.dumps(e, ensure_ascii=False) for e in errors) + "\n]\n")
    print(f"{len(errors)} errors sent by servers -> {sent_file.relative_to(root)}")


def made_message(pattern: str, text: str, line: int | None) -> str | None:
    """A message the pattern finds, with `text` as group 1 and `line` as group 2."""
    out = pattern.removeprefix("^").removesuffix("$").replace("\\x00?", "")
    out = out.replace("([^\\x00]*)", "\0", 1).replace("([0-9]+)", str(line))
    out = re.sub(r"\\(.)", r"\1", out).replace("\0", text)
    m = re.search(pattern, out)
    return out if m and (not m.lastindex or m.group(1) == text) else None


def thin(items: list, n: int) -> list:
    """At most n items, evenly spread, the first and last kept."""
    if len(items) <= n:
        return items
    return [items[round(i * (len(items) - 1) / (n - 1))] for i in range(n)]


if args.sent:
    refresh(args.sent)
specs = Specs.load(specs_dir)
sent = json.loads(sent_file.read_text())
stored = kw.stored_files()


def versions_of(engine: str, rules: list[dict]) -> list[str]:
    """The oldest and newest tested version and every boundary of the rules."""
    tested = sorted(stored.get(engine, {}), key=parse_version) or ["1.0.0"]
    out = {parse_version(tested[0]), parse_version(tested[-1])}
    out |= {parse_version(r[k]) for r in rules for k in ("since", "until") if r.get(k)}
    return [".".join(map(str, v)) for v in sorted(out)]


docs = {d["engine"]: d for d in specs.docs["errors"].values()}
sqls: dict[str, int] = {}
messages: dict[str, int] = {}
locations: dict[str, list] = {}


def index(table: dict[str, int], text: str) -> int:
    return table.setdefault(text, len(table))


def add_location(engine, version, sql, settings, code, message, fields) -> None:
    got = locate(specs, engine, version, sql, code, message or "", fields, settings)
    answer = None
    if got:
        answer = [got["rule"]]
        if "start" in got:
            answer += [to_bytes(sql, got["start"]), to_bytes(sql, got["end"]), bool(got.get("hint"))]
    row = [index(sqls, sql), None if code is None else str(code), None if message is None else index(messages, message),
           fields.get("position"), fields.get("line"), answer]
    key = json.dumps([engine, version, settings])
    if row not in locations.setdefault(key, []):
        locations[key].append(row)


# errors real servers sent
for e in sent:
    if e["sql"] is None:
        continue
    fields = {k: e[k] for k in ("position", "line") if k in e}
    for version in thin(e["versions"], 2):
        add_location(e["engine"], version, e["sql"], e["settings"], e["code"], e["message"], fields)

# errors made from the rules
for case_doc in specs.docs["errors-test"].values():
    for engine in case_doc["engines"]:
        rules = docs[engine]["location"]
        texts = [re.sub("[«»]", "", c["sql"]) for c in case_doc["cases"]]
        texts += ["", " \n\n SELECT a.b, `a`.`b`, \"a\".\"b\" FROM t\r\n WHERE b = 'x' ; ;", "SELECT 'ä€😀', ä FROM ö -- c\n/* open"]
        versions = versions_of(engine, rules)
        for n, sql in enumerate(texts):
            version = versions[n % len(versions)]
            lexer = lexer_for(specs, engine, version, {})
            toks = [t for t in lexer.tokens(sql) if t.kind not in SKIP]
            for rule in rules_for(specs, engine, version):
                code = rule.get("codes", [None])[0]
                if rule["kind"] == "position":
                    for position in range(len(sql) + 3):
                        add_location(engine, version, sql, {}, code, None, {"position": position})
                    continue
                if rule["kind"] in ("end", "unterminated", "none"):
                    message = made_message(rule["pattern"], "", 1) if "pattern" in rule else None
                    add_location(engine, version, sql, {}, code, message, {"line": 1})
                    continue
                candidates: list[tuple[str, int]] = [("", 1), ("nothing like it", 1)]
                for t in thin(toks, 4):
                    line = sql.count("\n", 0, t.start) + 1
                    rest, word = sql[t.start:], sql[t.start:t.end]
                    if rule["kind"] == "near-text":
                        limit = rule.get("cut_after_bytes", 80)
                        cut = rest.encode()[:limit].decode("utf-8", "replace")
                        candidates += [(rest, line), (rest.rstrip(" ;\n"), line), (cut, line), (rest, line + 1),
                                       (rest[:5] + rule.get("ellipsis", ""), line), (word, line)]
                    else:
                        candidates += [(word, line), (word.upper(), line), (word, line + 1)]
                        if t.value is not None:
                            candidates.append((t.value, line))
                if rule.get("name"):
                    for first, _last, name in thin(_name_runs(sql, toks), 4):
                        line = sql.count("\n", 0, first.start) + 1
                        candidates += [(name, line), ("db." + name, line), (name.swapcase(), line)]
                for text, line in dict.fromkeys(candidates):
                    message = made_message(rule["pattern"], text, line)
                    if message is not None:
                        fields = {"line": line} if rule.get("line") == "field" else {}
                        add_location(engine, version, sql, {}, code, message, fields)

# classes
classes: dict[str, list] = {}


def add_class(engine, version, code, message, severity) -> None:
    got = classify(specs, engine, version, code, message, {} if severity is None else {"severity": severity})
    got.pop("code")
    row = [None if code is None else str(code), None if message is None else index(messages, message), severity,
           {k: got[k] for k in sorted(got)}]
    if row not in classes.setdefault(json.dumps([engine, version]), []):
        classes[json.dumps([engine, version])].append(row)


for e in sent:
    for version in thin(e["versions"], 2):
        add_class(e["engine"], version, e["code"], e["message"], e.get("severity"))
for engine, doc in docs.items():
    for version in versions_of(engine, doc["classes"]) + ["0.0.1", "99.0.0"]:
        codes = {str(c): c for r in class_rules(specs, engine, version) for c in r.get("codes", [])}
        listed = [c["code"] for c in (resolve_list(specs, engine, version) or {"codes": []})["codes"]]
        codes |= {str(c): c for c in thin(listed, 60)} | {"no-such-code": "no-such-code", "-1": -1, "517": 517}
        if engine == "postgresql":
            codes = {k: str(c) for k, c in codes.items()}
        for code in codes.values():
            add_class(engine, version, code, None, None)
        add_class(engine, version, None, None, None)
        add_class(engine, version, None, "x", 20)
        add_class(engine, version, 1, None, 24) if engine != "postgresql" else None

commit = subprocess.run(["git", "-C", str(specs_dir), "rev-parse", "--short", "HEAD"], capture_output=True,
                        text=True).stdout.strip()
body = {
    "source": f"database-specs {commit or '?'} dbspecs show errors",
    "sql": list(sqls), "messages": list(messages),
    "locations": [{"engine": k[0], "version": k[1], "settings": k[2], "cases": v}
                  for k, v in ((json.loads(k), v) for k, v in locations.items())],
    "classes": [{"engine": k[0], "version": k[1], "cases": v} for k, v in ((json.loads(k), v) for k, v in classes.items())],
}
out = root / "tests" / "fixtures" / "errors.json"
out.write_text(json.dumps(body, ensure_ascii=False, separators=(",", ":")) + "\n")
located = [c[-1] for v in locations.values() for c in v]
print(f"{len(located)} locations ({sum(1 for a in located if a and len(a) > 1)} with a range), "
      f"{sum(len(v) for v in classes.values())} classes -> {out.relative_to(root)}")
