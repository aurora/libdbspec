# Roadmap

What libdbspec builds next, and in which order. The input is the list of requests of its first consumer, QueryMole
([libdbspec-requests.md](libdbspec-requests.md); QueryMole's ADR-0058 decides how QueryMole uses the library). This
file is the plan, not a decision: each step that changes the bundle format, the ABI's shape or the project's scope
gets its own ADR here (and in database-specs where it touches the data) before it is built.

Done so far: slices 1 and 2 of [ADR-0001](adr/0001-rust-library-with-c-abi-over-the-database-specs-bundle.md)
(detection, profiles, capabilities, keywords, lexer and splitter, query contracts, operations), the Pascal binding
(`bindings/pascal`), `dbspec-cli` (`cli/`), which shows the library's answers as text or JSON (each step below adds
its command there), and step 0: release `v0.1.0`.

## Rules for every step

These are the requests' own rules, and the library's:

- **Facts are data in database-specs, rules are code here.** Every step below has a data part (database-specs:
  schema, `BUNDLE-FORMAT.md`, a Python reference, tests against real servers) that comes first, and a library part
  that is tested against that reference (generated fixtures). A step is done when both are.
- **Unknown is never an error, and input never fails.** Where the specs say nothing, the answer is "unknown"; any
  text, however broken, gives a result, never an error status or a panic.
- **The editor is the main case:** fast on a statement of a few KB, usable on incomplete text.
- **Positions:** UTF-8 byte offsets (start inclusive, end exclusive), plus line and column on request. Columns count
  Unicode code points; the bindings convert to their own string unit (UTF-16 code units for Delphi and .NET).
- **The ABI only grows:** new functions bump `DBSPEC_ABI_VERSION_MINOR`; composite answers also as JSON.

## 0. Releases and the runtime bundle

*libdbspec.* Tagged releases with prebuilt libraries (Linux x64 for glibc 2.28, Windows x64, macOS arm64 since v0.5.0), the bundle and
checksums, and a fetch script for consumers. Nothing in QueryMole depends on libdbspec before this exists.
Decision: [ADR-0003](adr/0003-releases-with-prebuilt-libraries-and-the-bundle.md).
Done: releases `v0.1.0` (C ABI 0.6), `v0.2.0` (C ABI 0.8), `v0.3.0` (C ABI 0.9), `v0.4.0` (C ABI 0.10) and `v0.5.0` (C ABI 0.11, first with macOS). Still open: an explicit runtime build option in database-specs (ADR-0003, point 4).

## 1. Splitting for every engine

*Both.* The lexical rules exist for all seven engines; what is missing:

- per unit: **complete or unfinished tail** (no terminator before the end of the input), **statement or client
  command** (`DELIMITER`, `GO`, and psql meta-commands only if the specs call them client commands), line and column;
- **unit at an offset** ("run the statement under the cursor") without the caller splitting again;
- **settings changes:** the library cannot evaluate `SET sql_mode = CONCAT(@@sql_mode, ',ANSI_QUOTES')`. It marks a
  unit that changes a setting the lexical spec depends on; the client reads the new value from the server after
  running it and splits the rest with a derived profile (`dbspec_profile_with_setting`). The library never guesses
  a value;
- **corpus:** database-specs' `tests/split` has nine files; it grows to cover every case above for every engine,
  confirmed on the servers. An engine without split cases is not supported for splitting.

## 2. Highlighting

*Both.*

- **Token classes** with stable names: keyword (reserved / non-reserved, as the profile answers), data type,
  built-in function, identifier (quoted / unquoted), string, number, comment (line / block / executable), operator,
  punctuation, parameter / variable, client command, unterminated, unknown.
- **Lists of data types and built-in functions** per engine and version in database-specs, next to `keywords/`
  (research effort comparable to the keyword lists; until they exist the classes stay unknown, never guessed). With
  signatures (parameters, optional and variadic ones, return type), kind (scalar, aggregate, window) and a
  documentation link, so completion and signature help (step 2a) use the same data; descriptions in the project's
  own words, not copied from the manuals.
- **Context rules** as data where the lexer alone cannot decide (a non-reserved word followed by `(`, a keyword after
  `.`), applied by generic code.
- ~~Line by line~~: superseded by [ADR-0005](adr/0005-editor-api-reclassify-from-a-unit-boundary.md): the context
  rules look at the whole statement, so an editor classifies again from the start of the changed unit with that
  unit's terminator.

Done (ABI 0.8): token classes with the context rules, type and function lists (`dbspec_profile_highlight`,
conformant with `dbspecs show highlight`), and from step 1: complete / unfinished tail, client commands, setting
changes, the terminator per unit, the unit at an offset. Still open in step 1: line and column (the client has the
lines; the Pascal binding gives offsets in its string unit).

## 2a. Code completion, level 1

*Both.* Decision: [ADR-0004](adr/0004-code-completion-context-from-the-library-schema-from-the-client.md).
The library answers what fits at an offset; the client fills in the database's names from its own schema cache
(filled with the introspection queries) and ranks and shows them. The library never sees the schema.

- **Complete at offset:** for the unit around the offset, the slots that fit (keyword, function, data type, schema,
  table, column, new alias), the qualifier before the cursor resolved to a relation in scope, the relations in scope
  (tables with aliases, CTEs, derived tables), the range the choice replaces, and the spec candidates (keywords,
  functions with signatures, types) for the engine and version. JSON first. Unknown where the rules cannot decide.
- **Signature help:** the function call and the argument index at the offset, with the signature from the data.
- **Context rules as data** in database-specs: which keywords open which slot, how relations and aliases are
  introduced; a corpus of cursor positions with the expected answers, as for splitting.
- Needs the function and data type lists of step 2.

Done (ABI 0.10): `dbspec_profile_complete`, `dbspec_profile_functions`, `dbspec_profile_types`, conformant with
`dbspecs show complete` / `functions` / `types`. Open: the reference's fixed word lists (which words before `(` are no
calls, what starts a subquery, ...) are in the library's code because the bundle does not have them; database-specs
should put them into the bundle. The same goes for the words of the WITH prefix in the statement classification.

## 3. Statements and server errors

*Both; small data steps, independent of the grammars, high value for a client.* In this order:

1. **Server error location:** per engine, patterns that turn an error message into a range of the statement (MySQL /
   MariaDB "near '...' at line N", PostgreSQL's character position, SQL Server's line, SQLite's "near ..."). An
   `errors/` section in database-specs, cases provoked on the servers; `locate_error(profile, statement, code, text)`.
2. **Error catalogue:** error number or SQLSTATE to a symbolic name and a class (connection lost, deadlock / retry,
   duplicate key, permission, syntax, timeout, out of memory).
3. **Statement classification** from the first tokens (`dml.select`, `ddl.create-table`, ...), and **statement facts**
   derived from it: returns rows, reads / writes, implicit commit, allowed in a transaction, changes the session
   (`USE`, `SET`).

Done (ABI 0.9): `dbspec_profile_locate_error`, `dbspec_profile_error_info`, `dbspec_profile_classify`, conformant with
`dbspecs show errors` / `show statement`.

## 4. Syntax check with positions

*Both; the largest step, in database-specs first.* Today database-specs has about fifteen curated grammars per
engine (93 files) and a Python matcher that answers only "matches / does not match". The order:

1. **Coverage as data:** per statement, engine and version, whether the grammar is complete, partial (uses the loose
   stand-ins `expression` / `tokens`) or absent. Without it no answer may say "error".
2. **A reference matcher with diagnostics in database-specs** (Python): the first token the grammar cannot take, the
   set of expected tokens, "incomplete" (input ended, as while typing) distinct from "wrong here", a stable code;
   tested on a corpus of valid and invalid statements confirmed on the servers.
3. **The matcher in libdbspec**, conformance-tested against that reference like the lexer; within the editor budget.
   Two rules of the bundle wait for it: a parameter is its sign and one more token (format 11), and an unterminated
   comment is an error unless the comment rule's `may_stay_open` allows it (format 12).
4. **Code completion, level 2** (ADR-0004): the matcher's expected-token set at an offset and the grammars'
   **identifier roles** (table, column, schema, function reference; alias and CTE definitions, data in
   database-specs), with the same answer as level 1 (step 2a). It replaces level 1 for statements whose grammar is
   complete; level 1 stays the fallback.

Its value grows with the grammar coverage, which is research in database-specs; until a statement has a complete
grammar, the check says nothing about it.

## 5. Grammar documentation

*Mostly database-specs.* Per engine and version the list of documented statements; one statement's grammar as W3C
EBNF text filtered to the version (database-specs has `grammar_to_ebnf`), as a JSON diagram model (sequence, choice,
optional, repetition, terminal, non-terminal, with annotations) for clients that draw it themselves, and optionally
the SVG database-specs already builds.

## 6. Smaller items, as the client's features need them

- **Logical types:** protocol type codes (MySQL wire types, PostgreSQL OIDs, TDS types, SQLite affinity) to a small
  set of logical types with alignment and editability hints (ADR-0001: "later").
- **Literal rendering** by logical type (`X'..'`, `0x..`, `E'..'`, `N'..'`).
- **Identifier rules:** maximum length, case folding (PostgreSQL lower case, SQL Server per collation, MySQL per
  `lower_case_table_names`), when quoting is needed, unquoting.
- **Operations for client menus:** pagination (`LIMIT` / `TOP` / `FETCH FIRST`), `EXPLAIN` (plain, with analysis),
  listing and ending sessions, checked against QueryMole's `docs/multi-database-inventory.md`.
- **Light statement analysis (stretch, last):** tables, aliases and CTE names of a `SELECT`, the clause at the cursor;
  only for statements with complete grammars. Completion level 1 (step 2a) already answers the relations in scope from
  tokens and rules; this item is the grammar-based version of it.

## Out of scope

Not libdbspec's (ADR-0004): the schema cache and its refresh, ranking and presentation of completions (the client);
semantic checks against the schema (not planned; a library of its own if ever); a SQL formatter and a language server
(projects of their own on top of libdbspec if needed; QueryMole binds SynEdit natively).

## What database-specs needs to collect

In the order of the steps above; each is designed there (schema, `BUNDLE-FORMAT.md`, Python reference, tests on the
servers):

| Data | For step |
|------|----------|
| Split corpus for every engine; client commands; statements that change a lexical setting | 1 |
| Token classes; data types and built-in functions with signatures; context rules for highlighting | 2 |
| Completion context rules and a corpus of cursor positions | 2a |
| Error location patterns, error catalogue, statement classification | 3 |
| Grammar coverage, reference matcher with diagnostics, expression grammar (`query.expressions`), identifier roles | 4 |
| Statement lists, EBNF and diagram model per version | 5 |

## Bundle size

The bundle as database-specs builds it in a clean checkout has no `verification` section (it is added only after
`dbspecs test`): 2.2 MB, 0.25 MB compressed, of which `syntax` is 0.7 MB. Steps 4 and 5 need `syntax` at run time, so
the runtime bundle keeps it; there is no separate "without syntax" bundle unless a consumer shows the size matters.
