<!-- SPDX-License-Identifier: MPL-2.0 -->
# What QueryMole asks of libdbspec and database-specs

Written for the development of **libdbspec** (`aurora/libdbspec`, the Rust library with a C ABI) and **database-specs**
(the data it reads). The text can be handed to whoever works on them. It is a list of requests from the first
consumer, not a commitment of either project; each item says which of the two projects it touches. The decision on
how QueryMole uses libdbspec is ADR-0058; this file is what that ADR is waiting for.

QueryMole is a database client (a revival of MySQL Query Browser, Free Pascal / Lazarus). In the long run it is to
support **every database libdbspec supports** (MySQL, MariaDB, PostgreSQL, SQL Server, SQLite, Manticore, Sphinx and
whatever follows): the SQL editor, the script runner, the schema tree, the result grid and the table editor ask the
library instead of keeping tables of their own.

## Rules that apply to every request

- **Facts stay in database-specs.** A new dialect or version is data and a test there, not code in libdbspec
  (libdbspec ADR-0001, decision 3).
- **Unknown is never an error.** Where the specs say nothing (a statement without a grammar, a function not listed),
  the answer is "unknown", never "wrong". A client must be able to show nothing rather than something false.
- **Never fails on input.** Whatever the user has typed, including half statements, unterminated strings and binary
  rubbish, gives a result, not an error status, and no panic (as the lexer already does).
- **The editor case is the main case.** The input is a text being edited, re-checked after every few keystrokes:
  fast (a statement of a few KB in well under 10 ms, a script of 1 MB tokenised without re-reading the world), and
  results usable while the text is incomplete.
- **Positions:** UTF-8 byte offsets (start inclusive, end exclusive) plus 1-based line and column (columns in
  characters), so that a Pascal, a .NET and a Python client can all map them onto their text.
- **Thread-safe handles, ABI only grows within a major version** (as now). Composite answers also as JSON so that a
  consumer can start without binding every accessor (as now).
- **Tested against real servers,** as database-specs does it: each new capability comes with test cases that run on
  the engines it covers.

## 1. Statement splitting for every supported database

*Touches both.* Splitting exists (`dbspec_profile_split`, the lexical specs). QueryMole needs it for **all** engines:

- the script runner and the editor split text into the units to send: `;` and the engine's client commands
  (`DELIMITER` for MySQL/MariaDB, `GO` for SQL Server, `\` meta-commands of psql only if the specs call them client
  commands), **bodies that contain the terminator** (PostgreSQL `$$ ... $$` and `$tag$`, `CREATE FUNCTION ... AS`,
  MySQL `BEGIN ... END`, `CREATE TRIGGER` bodies in SQLite, T-SQL batches and `BEGIN ... END` blocks), executable
  comments (MySQL `/*! ... */`, MariaDB `/*M! ... */`), and quoting that depends on session settings
  (`ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`, `standard_conforming_strings`, `QUOTED_IDENTIFIER`);
- every unit carries: its byte range and line/column, its text as to be sent (without the terminator or client
  command), whether it is a **statement or a client command**, whether it is **complete** (terminated) or the
  unfinished tail, and the settings in force at its start (so that `SET sql_mode` inside a script changes how the
  rest is read);
- **statement at an offset:** "which unit contains byte N" without splitting the whole script again (for "run the
  statement under the cursor");
- test corpus: for each engine the scripts of database-specs' own tests (its setup scripts are already split), plus
  scripts for the cases above, with expected unit lists. An engine without a splitter test is not "supported".

Acceptance: for every engine in the bundle `split` gives the expected units for the corpus; the corpus is part of
the bundle's tests, not of the client.

## 2. Highlighting rules

*Touches both.* Tokens with kinds exist; a highlighter needs more:

- **Classes**, stable names that clients map to colours: keyword (reserved / non-reserved, as the profile knows),
  data type, built-in function, identifier (unquoted, quoted), schema/table/column are *not* asked for (that is
  not lexical), string, number, comment (line, block, executable), operator, punctuation, parameter / variable
  (`?`, `:name`, `$1`, `@v`, `@@sysvar`), client command, unterminated string/comment, unknown. The data behind
  "built-in function" and "data type" (lists per engine and version) belong in database-specs, next to `keywords/`.
- **Context where the lexer alone cannot decide:** a non-reserved word that is a function when followed by `(`; a
  keyword that is a name after `.`; `LIMIT` as keyword but `limit` as column where the engine allows it.
- **Line-based and incremental use:** editors such as SynEdit re-highlight one line at a time with the state at the
  line's start (inside a block comment, a string, a dollar-quoted body, a `DELIMITER` mode). Offer
  `highlight(line, state_in) -> tokens, state_out` with an opaque, small, copyable state, and a function to
  recompute from a changed line until the state matches the old one. Alternatively tokens for a whole text with
  stable output so the client can diff; the line-based form is what an editor needs.
- Acceptance: for each engine the token classes of a corpus of statements (all lexical features of the engine's
  spec) match expected lists; keyword lists are identical to what `dbspec_profile_keyword` answers.

## 3. Syntax check with positions

*Touches both; the larger piece.* The aim: an application shows **where** a statement is wrong, in the editor while
the user types, and after the server has refused a statement.

database-specs already has curated EBNF per statement and engine (`syntax/<area>/<statement>/<engine>.ebnf` with
`@since` / `@until` annotations) and a matcher in Python (`tooling/dbspecs/ebnf.py`) that answers only
"matches / does not match". What is needed:

1. **Statement classification:** from the first tokens, which statement this is (`ddl.create-table`, `dml.select`, ...)
   and whether a grammar exists for it for this engine and version. No grammar = no diagnostics (see the rules).
2. **A matcher in libdbspec** that returns **diagnostics**: the byte range of the first token the grammar cannot
   take (and the end of the statement where input ended too early), the **set of expected tokens** at that point,
   what was found, severity (`error` only where the grammar is complete for that statement; `unknown` where it uses
   the loose stand-ins `expression` / `tokens`, so that a clause inside is not reported), and a stable code.
   "Incomplete" (the statement may still continue, as while typing) is a different answer from "wrong here".
3. **Version and settings aware,** as the grammar annotations and the lexer already are.
4. **Grammar coverage per statement** as data (complete / partial / none) in database-specs, so that the library and
   the client know when a "no error" means "checked" and when "not looked at".
5. **Locating a server error** (the second case: the statement ran and failed): per engine, patterns that read an
   error number or SQLSTATE and message into a position in the statement: MySQL/MariaDB "... near '...' at line N",
   PostgreSQL's reported character position, SQL Server's line number, SQLite's "near ...". A function
   `locate_error(profile, statement, error_code, error_text) -> range or none`. The patterns are data
   (a new `errors/` section in database-specs, tested against real servers by provoking the errors).
6. **Completion candidates for free:** the expected-token set at the cursor is exactly what a keyword completion
   offers. Expose it for a given offset.

Acceptance: a corpus of valid and invalid statements per engine (invalid ones with the expected error range and
expected tokens, produced and confirmed by running them on the servers), no false error on a valid statement of
the corpus, and latency within the editor budget above.

## 4. Documentation from the grammars (EBNF and diagrams)

*Mostly database-specs, a little libdbspec.* QueryMole wants to show the statement syntax as documentation, for
servers that have no help tables (everything but MySQL/MariaDB). Needed at run time, from the bundle:

- the list of documented statements per engine and version (id, title, description, notes, examples, `since`);
- the grammar of one statement as **W3C EBNF text**, filtered to the version (Python has `grammar_to_ebnf`);
- the grammar as a **diagram model**, a small JSON tree (sequence, choice, optional, repetition, terminal,
  non-terminal, with the version annotations and notes on the nodes), so that a client draws it with its own toolkit
  in its own colours and fonts. QueryMole's help panel is not a web view that can show an SVG;
- optionally the **ready-made SVG** railroad diagram (database-specs builds them already for `dist/syntax/`) with
  colours as CSS variables, for clients that can show SVG.

Acceptance: for every grammar in the bundle the three forms exist and agree; a test renders each and compares the
EBNF text round trip.

## 5. What else a client like QueryMole needs

Suggested, in the order I would do them after 1 to 4. Each is small, and each replaces a table in the client.

- **Statement facts:** returns rows or not; reads or writes; causes an implicit commit (MySQL DDL), can run inside a
  transaction (PostgreSQL yes, MySQL DDL no); is a `USE` / `SET` that changes the session. Derived from the
  classification in 3. The client decides result tab vs. "n rows affected", and whether it may wrap or append.
- **Server error catalogue:** error number or SQLSTATE to a symbolic name and a class (connection lost, deadlock /
  retry, duplicate key, permission, syntax, timeout, out of memory). The client reconnects on "connection lost" and
  offers retry on "deadlock" without a table of numbers per engine.
- **Pagination, `EXPLAIN` and "kill query":** the operation templates for `LIMIT n OFFSET m` / `TOP` / `FETCH FIRST`,
  for `EXPLAIN` (plain, with analysis), for listing and ending sessions. (`session.cancel-query` exists.) Check the
  operations against the features of the client's menus (QueryMole's `docs/multi-database-inventory.md`).
- **Identifier rules:** maximum length per engine, case folding (PostgreSQL folds unquoted names to lower case, SQL
  Server follows the collation, MySQL depends on `lower_case_table_names`), when a name needs quoting, `Unquote`.
  The table editor validates names and compares schema names with them.
- **Literal rendering by logical type** (date, binary, boolean, UUID, bit) for generated `INSERT` statements and
  exports: `X'..'`, `0x..`, `E'..'`, `N'..'` as the dialect wants it. Quoting of strings and identifiers exists.
- **Logical types:** the protocol's type codes (MySQL wire types, PostgreSQL OIDs, TDS types, SQLite affinity) to a
  small set of logical types (integer, decimal, float, text, binary, date, time, timestamp, boolean, json, other) with
  alignment and editability hints; the result grid and the exports use this. (Listed as "later" in libdbspec's
  ADR-0001.)
- **Light statement analysis (stretch):** the tables, aliases and CTE names a `SELECT` refers to, and the clause
  the cursor is in. It decides whether a result can be edited, feeds a query builder and table-name completion. It
  needs a real parse of `SELECT`, not the loose grammar; do it last and only for statements with complete grammars.
- **A bundle without the parts a client does not read at run time** (`verification`, and `syntax` for clients that
  do not use 3 and 4): ADR-0058 of QueryMole asks for such a *runtime bundle*.

## Suggested order

1. Splitting for all engines with corpus (1), highlighting classes and the line-based interface (2): QueryMole's
   PostgreSQL step and the editor depend on them.
2. Syntax check with positions (3, points 1 to 4), then error location (3, point 5).
3. Documentation model (4).
4. The small items of 5 as the client's features need them.

Tagged releases of libdbspec with `dbspec.dll` / `libdbspec.so` and a runtime bundle (ADR-0058, "Follow-ups") come
before QueryMole depends on any of this.
