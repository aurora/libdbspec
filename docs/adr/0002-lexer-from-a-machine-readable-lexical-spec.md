# ADR-0002 — A lexer from a machine-readable lexical spec (bundle format 3 first)

- Status: Accepted
- Date: 2026-12-11
- Deciders: Harald Lapp (project owner)

## Context

Slice 1 of ADR-0001 ends with "a lexer driven by the lexical spec (tokens for highlighting, statement splitting
including client delimiter commands)". Detection, profiles, capabilities and keywords are built (ABI 0.3). The lexer
is the piece QueryMole needs most for scripts: ADR-0036 and `docs/multi-database-inventory.md` there name statement
splitting per dialect and highlighting.

A review of database-specs' `lexical/*.yaml` (bundle `format_version` 2) and of its Python tokenizer
(`tooling/dbspecs/ebnf.py`, `tokenize`) shows that the lexical spec does not yet carry what a lexer needs. Much of it
is in prose notes, and the one tokenizer that exists encodes the rest in code:

- **Quote forms beyond open/close.** PostgreSQL's dollar quoting is written `open: "$tag$"`; what a tag is lives in a
  note. The MySQL character set introducer is `prefix: "_"`, meaning `_` plus a character set name; `ebnf.py`
  special-cases `prefix == "_"`.
- **Escapes under session settings.** `NO_BACKSLASH_ESCAPES` (MySQL, MariaDB) and `standard_conforming_strings`
  (PostgreSQL) switch backslash escapes, but `escape` is a plain list; the condition is a note. Quotes already have
  `when`, escapes do not.
- **Comments.** `open: "-- "` plus `requires_trailing_whitespace` contradict each other (a tab or newline after `--`
  also opens the comment). Executable comments `/*!80013 ... */` are version-gated and their content is SQL; the
  version encoding is a note. MariaDB's `/*+` is a plain comment before 12.0 and a hint after; the entry has no range.
- **Words and numbers.** `unquoted_pattern` says which names need no quoting, not what a lexer reads as one word
  (MySQL names may start with a digit; `1e3` is a number). Number literals have no spec at all; their version
  boundaries (PostgreSQL 16 `0x1F` / `1_000`, SQLite 3.46 `_`, T-SQL money `$1.5`) are notes. `ebnf.py` uses one
  hard-coded number regex and a hard-coded two-character operator list; `operators` lists only dialect-specific
  operators.
- **Client-side commands.** The `DELIMITER` command's syntax is "mysql CLI convention". The T-SQL batch separator is
  the string `GO`; that it stands alone on its line, takes an optional count and owns the preceding line break is
  prose.
- **Blocks.** Where `;` does not end a statement — PostgreSQL 14+ `BEGIN ATOMIC ... END`, MariaDB `BEGIN NOT ATOMIC
  ... END` and `IF ... END IF` sent without `DELIMITER`, SQLite `CREATE TRIGGER ... BEGIN ... END` — `body_quoting`
  holds only prose.

A lexer written against this bundle would have to know engines (the `_` prefix, `$tag$`, `GO`, `BEGIN ATOMIC`), which
ADR-0001 decision 3 forbids, or it would split PostgreSQL functions, MySQL procedures and T-SQL scripts wrongly —
exactly the scripts a client needs the splitter for. And there is no reference to test it against: `ebnf.py`'s
tokenizer drops comments and knows neither executable comments, delimiters nor batches.

## Decision

1. **database-specs first.** The lexical schema is extended until a lexer can be written from the bundle alone. The
   change is breaking (existing fields change meaning, e.g. comment `open`), so the bundle becomes `format_version` 3,
   recorded in `BUNDLE-FORMAT.md`. The areas, with the intended shape (exact field names are settled in
   database-specs, together with the reference implementation):
   - **Words:** `identifiers.word_pattern`, the regex for one unquoted word (identifier or keyword) as the lexer reads
     it, separate from `unquoted_pattern`.
   - **Numbers:** a versioned list of number literal patterns with a kind (integer, decimal, float, hex, binary,
     money, ...). Where a number and a word both match, the longer match wins, the number on a tie (MySQL `123abc` is
     a name, `1e3` a number; PostgreSQL before 16 reads `123abc` as a number and a word because its word pattern
     cannot start with a digit).
   - **Operators:** the complete list of multi-character operators the lexer keeps together, not only the
     dialect-specific ones; everything else is one character of punctuation.
   - **Quotes:** a tag pattern for tagged quotes (dollar quoting: `$`, an optional tag, `$`; ends at the same
     delimiter; no escapes), a `prefix_pattern` beside `prefix` (character set introducers), and escapes that can
     carry `when` like quotes do.
   - **Comments:** `open` is the exact opening text; `requires_trailing_whitespace` means whitespace, a control
     character or the end of input must follow. Executable comments get their version encoding as data (digits after
     the opener, `MMmmpp`, major as long as needed), so a lexer can tell whether the content runs on the profile's
     version. Ranges where a comment kind changes are entries with `since` / `until` (content, not format).
   - **Client commands:** `client_delimiter_command` and `batch_separator` get defined semantics: where they are
     recognized (start of a statement / alone on a line), what follows (the new terminator / an optional count),
     which characters belong to them (the separator's line break). `batch_separator` becomes an object.
   - **Blocks:** `body_quoting` is replaced by machine-readable block rules: word sequences that open and close a
     block in which the terminator does not end the statement, versioned and conditional like other entries,
     recognized only where a statement can start (so MariaDB's `IF(` function never opens a block). This is the
     least certain part: the rules are designed against what each engine's own client does (psql, `sqlite3_complete`,
     the mariadb client) and against real servers. Where a dialect's blocks cannot be expressed this way, the spec
     says so and the splitter documents that such scripts need the delimiter command or the batch separator.
   - **Settings:** the matching rule for `when` is defined: the caller passes a setting's current value as text
     (`@@sql_mode`, `QUOTED_IDENTIFIER`, `standard_conforming_strings`); a value is a comma-separated list and the
     condition holds when one item equals `value`, ignoring case. An unknown setting is unset: `enables` rules are
     off, `disables` rules are on. MySQL and MariaDB report combination modes (`ANSI`, `ORACLE`) expanded in
     `@@sql_mode`, so implied modes need no extra data.
2. **A reference lexer and splitter in database-specs.** `tooling/dbspecs` gets one lexer and one splitter driven only
   by the format-3 spec, reachable as `dbspecs show tokens` / `dbspecs show split` (engine, version, settings, SQL).
   The grammar checks use the same lexer instead of `ebnf.py`'s `tokenize`, so every syntax example checked on real
   servers also exercises it. Splitting is tested on real servers: test scripts per engine (procedures, functions,
   triggers, executable comments, delimiters, batches) are split by the reference splitter and every part has to run
   on the target; the expected parts are part of the test.
3. **Then libdbspec.** The lexer works on a profile (ADR-0001 decision 4), which gains the session settings the
   specs refer to. It returns tokens with byte offsets, a kind and a sub-kind (string kind, comment kind, parameter
   kind, ...), and never fails: unterminated quotes and comments become tokens of their own kind that run to the end
   of the input. Executable comments yield an opening token, the content as SQL tokens, and a closing token, with a
   flag whether the content runs on the profile's version. The splitter returns statements as byte ranges plus the
   client commands it consumed (new terminator, batch count), so a client can map results back to the editor. Both
   are typed functions at the C ABI with JSON forms, as ADR-0001 decision 6 asks. Keyword classification of words
   uses the profile's keyword list (already built).
4. **Conformance against the reference.** libdbspec's fixtures are generated from `dbspecs show tokens` / `split` over
   a corpus database-specs already has (every SQL text in `syntax/*/syntax.yaml` and the test scripts) plus the new
   splitting scripts, for every engine and version series; a generator script like the existing ones.
5. **Format versions.** libdbspec moves to `SUPPORTED_FORMAT_VERSIONS = [3]` with the submodule; dropping format 2 is
   acceptable while the ABI is `0.x`.

## Consequences

### Positive

- The lexer contains no engine knowledge; a new dialect or a fixed quoting rule is a database-specs change, as
  ADR-0001 promised.
- database-specs' own grammar checks get a lexer that handles comments, executable comments and settings; today's
  `tokenize` silently diverges from the spec (hard-coded number regex, operator list, `_` prefix).
- Splitting is verified on real servers, not just against expectations written by hand.
- Prose notes that consumers had to read become data; other consumers (generated code in client projects) gain the
  same.

### Negative

- The lexer is delayed by a substantial database-specs change: schema, all eight lexical files, a reference lexer and
  splitter, server tests for splitting, and the grammar checks moved to the new lexer (their results must not
  change, which needs a full `dbspecs test --extended`).
- Format 3 breaks every consumer of the bundle at once; today that is only libdbspec.
- Block rules are the risky part. A word-sequence model may not cover every construct (MariaDB compound statements
  with labels, PostgreSQL `CASE ... END` inside `BEGIN ATOMIC`); some scripts may still need `DELIMITER` / `GO`,
  documented rather than guessed.
- Two implementations of the same lexer (Python reference, Rust) must stay in step; the conformance fixtures are the
  only guard.

## Alternatives considered

- **A lexer from today's spec.** Quotes, strings, comments, parameters, variables and `;` are expressible now. Rejected:
  it splits exactly the scripts that matter (functions, procedures, triggers, batches) wrongly, and its gaps would
  be filled with special cases later anyway.
- **Engine rules in libdbspec.** Fast, and the Rust code could follow psql / sqlite3 / mysql client sources directly.
  Rejected by ADR-0001 decision 3; the Python tooling would keep its own diverging rules.
- **One tokenizer regex per dialect in the spec.** Compact, but the portable regex subset has no back-references
  (dollar-quote tags), no nesting (PostgreSQL block comments, blocks) and no state (settings, delimiter changes).
- **An existing SQL tokenizer (e.g. sqlparser-rs).** Has dialects, but its own engine knowledge, no versions, no
  session settings, and nothing the Python tooling could share; answers would drift from the specs.
- **Let the server split** (send the script, let the server reject what does not parse). Impossible for highlighting
  and offline editing, and destructive for scripts with side effects.

## Related

- ADR-0001 — slice 1 (lexer), decision 3 (no engine knowledge), decision 4 (profiles), decision 6 (typed functions and
  JSON), decision 7 (conformance with the Python tooling).
- database-specs `schemas/lexical.schema.json`, `lexical/*.yaml`, `tooling/dbspecs/ebnf.py` (`tokenize`),
  `BUNDLE-FORMAT.md`.
- QueryMole ADR-0036 and `docs/multi-database-inventory.md` — statement splitting and highlighting per dialect.
