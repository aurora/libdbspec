# libdbspec

A Rust library with a stable C ABI that reads the bundle of
[database-specs](https://github.com/aurora/database-specs) (`db-specs.json`) and answers questions about
SQL engines from it: which engine and version a server is, what it supports, how its SQL is tokenized.
It holds no database facts of its own; a new engine or version is a change to database-specs only.

Status: early. The ABI is `0.x` and not stable yet. What exists: loading the bundle (format version
check), the ABI basics (status codes, per-thread error messages, string ownership, no panics across the
boundary), engine detection, and per server a profile with capability and keyword lookup, a lexer and a
statement splitter (slice 1 of
[ADR-0001](docs/adr/0001-rust-library-with-c-abi-over-the-database-specs-bundle.md)), and slice 2: query
contracts (the SQL variant, inline parameters, placeholders in the driver's style, transforms, quoting) and client
operations (statements rendered from the operation templates). A Pascal binding (Free Pascal, Delphi) is in
[bindings/pascal](bindings/pascal/README.md).

## Getting it

Releases ([ADR-0003](docs/adr/0003-releases-with-prebuilt-libraries-and-the-bundle.md)) carry `libdbspec.so` (Linux
x64, glibc 2.28 or newer), `dbspec.dll` with its import library (Windows x64, MinGW, no runtime DLLs), since
v0.5.0 `libdbspec.dylib` (Apple Silicon, macOS 11 or newer), the header,
the bundle `db-specs.json` the release was tested with, and `SHA256SUMS`. Ship the library and the bundle next to
your program. `scripts/fetch-release.py DEST` downloads and checks them for the tag a checkout (for example a
submodule) is on; on a commit that is not a release tag it exits with 3, and you build from source:
`cargo build --release` and `scripts/build-bundle.sh`.

## Using it from C (or Pascal, .NET, ...)

```c
#include "dbspec.h"

DbspecSpecs *specs = NULL;
if (dbspec_specs_load_file("db-specs.json", &specs) != DBSPEC_STATUS_OK) {
    fprintf(stderr, "%s\n", dbspec_last_error());
    return 1;
}
char *ids = NULL;
if (dbspec_specs_engine_ids_json(specs, &ids) == DBSPEC_STATUS_OK) {
    puts(ids);
    dbspec_string_free(ids);
}
dbspec_specs_free(specs);
```

### Detecting engine and version

The library runs no queries. It names the queries detection needs on a wire protocol; the caller runs
each once on its connection and hands the answers back:

```c
size_t count = 0;
dbspec_detection_query_count(specs, "mysql", &count);
const char *answers[8];
for (size_t i = 0; i < count; i++) {
    const char *query = NULL;               /* NULL = the handshake's version text */
    dbspec_detection_query(specs, "mysql", i, &query);
    answers[i] = query ? run_first_value(conn, query)       /* NULL if the query failed */
                       : mysql_get_server_info(conn);
}
DbspecDetected found;
if (dbspec_detect(specs, "mysql", answers, count, &found) == DBSPEC_STATUS_OK && found.engine)
    printf("%s %u.%u.%u\n", found.engine, found.major, found.minor, found.patch);   /* mariadb 11.4.5 */
```

The algorithm (order of engines, which query or handshake, which pattern) comes entirely from the
bundle: database-specs' README, "Engine detection".

### Profile: capabilities and keywords

A profile is one server: an engine and its version. Create one per connection; it stays valid after
`dbspec_specs_free`.

```c
DbspecProfile *profile = NULL;
dbspec_profile_new(specs, found.engine, found.major, found.minor, found.patch, &profile);

DbspecSupport support;                      /* SUPPORTED, PARTIAL, UNSUPPORTED or UNKNOWN */
dbspec_profile_capability(profile, "dml.returning", &support);

DbspecKeyword keyword;                      /* RESERVED, NONRESERVED, NOT_KEYWORD, NOT_RESERVED or UNKNOWN */
dbspec_profile_keyword(profile, "rank", &keyword);

char *json = NULL;                          /* all capabilities with notes, the keyword lists */
dbspec_profile_json(profile, &json);
dbspec_string_free(json);
dbspec_profile_free(profile);
```

`UNKNOWN` means database-specs has not researched it, never that it is unsupported. Version ranges and
which keyword list applies to an untested version follow database-specs' README, "Conventions".

### Tokens and statement splitting

Lexing depends on the server version and on session settings (`sql_mode` `ANSI_QUOTES` /
`NO_BACKSLASH_ESCAPES`, `standard_conforming_strings`, `QUOTED_IDENTIFIER`). Read them from the session and give
them to a new profile; profiles are immutable:

```c
DbspecProfile *session = NULL;              /* value: SELECT @@sql_mode */
dbspec_profile_with_setting(profile, "sql_mode", "STRICT_TRANS_TABLES,ANSI_QUOTES", &session);

DbspecUnitList *units = NULL;               /* what to send: statements, or T-SQL batches */
dbspec_profile_split(session, script, strlen(script), &units);
for (size_t i = 0; i < dbspec_unit_list_len(units); i++) {
    DbspecUnit u;                           /* bytes u.start..u.end; DELIMITER / GO are consumed */
    dbspec_unit_list_get(units, i, &u);
    if (u.kind == DBSPEC_UNIT_KIND_CLIENT_COMMAND) continue;   /* \G, source, .tables: the client's, not SQL */
    send(conn, script + u.start, u.end - u.start, u.has_repeat ? u.repeat : 1);
}
dbspec_unit_list_free(units);

DbspecHighlightList *classes = NULL;        /* for highlighting: class, lexer kind, byte offsets */
dbspec_profile_highlight(session, text, strlen(text), NULL, &classes);
/* dbspec_highlight_list_len / _get / _free; dbspec_token_class_name(c.token_class) -> "keyword.reserved" */
```

The lexer never fails on SQL: an unterminated string or comment runs to the end of the input and is flagged.
Input must be UTF-8. JSON forms: `dbspec_profile_tokens_json`, `dbspec_profile_split_json` (the format of
`dbspecs show tokens` / `split`). Commands of the vendors' command-line clients (`\G`, `source f.sql`, psql's `\x`,
sqlite3's `.tables`) are tokens and units of kind `CLIENT_COMMAND` (ABI 0.7), never sent. The JSON form of a unit also
says `"complete": false` for an unfinished last unit (the script ends inside a block, string or comment) and
`"changes_setting": [...]` for a unit that changes a setting the lexical rules depend on (`SET sql_mode = ...`): run
it, read the value back and split the rest with `dbspec_profile_with_setting`. The same is in the C form with
`dbspec_unit_list_info` (ABI 0.8): `complete`, the changed settings and the **terminator in effect at the unit's
start**; `dbspec_unit_list_find` gives the unit under a cursor offset.

An executable comment is cut at every terminator inside it, as the vendors' command-line clients do. With
`DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS` (`dbspec_profile_split_with`, ABI 0.11) it stays whole, which the server
accepts: `/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END */` is one unit instead of three.

**Highlighting** (ABI 0.8): `dbspec_profile_highlight` gives every token but whitespace a class (`DbspecTokenClass`,
database-specs' names: `keyword.reserved`, `type`, `function`, `identifier`, `comment.executable`, ...), the dialect's
context rules and the version's type and function lists applied; `dbspec_profile_highlight_json` is the format of
`dbspecs show highlight`. The rules look at the whole statement (`INT` in a `CREATE TABLE` column list is `type`), so an
editor does not keep a state per line: it classifies again from the start of the unit a change is in, passing that
unit's terminator (`dbspec_profile_highlight` / `dbspec_profile_split_from`), and maps the tokens to its lines
([ADR-0005](docs/adr/0005-editor-api-reclassify-from-a-unit-boundary.md)). The rules (blocks such as `BEGIN ATOMIC ... END`, executable comments, `DELIMITER`,
`GO`) come from the bundle: database-specs' README, "Lexing and splitting";
[ADR-0002](docs/adr/0002-lexer-from-a-machine-readable-lexical-spec.md).

### Server errors and statement facts

Since ABI 0.9; the rules and code lists are the bundle's (database-specs' README, "Server errors", "Statement
classification").

```c
DbspecServerError error = {0};              /* what the server sent; also position, line, severity */
error.code = "1064";                        /* the SQLSTATE for PostgreSQL */
error.message = mysql_error(conn);

DbspecErrorLocation at;                     /* sql: the statement exactly as sent */
dbspec_profile_locate_error(session, sql, len, &error, &at);
if (at.located) mark(at.start, at.end);     /* bytes; at.hint: only a name the message mentions */

DbspecErrorInfo *info = NULL;
DbspecErrorDetails d;                       /* d.error_class "deadlock", d.name "ER_LOCK_DEADLOCK", d.retry */
dbspec_profile_error_info(session, &error, &info);
dbspec_error_info_get(info, &d);            /* the strings live until dbspec_error_info_free(info) */

DbspecStatementInfoList *facts = NULL;      /* one unit: rows, writes, transaction, what it changes */
dbspec_profile_classify(session, sql, len, &facts);
/* dbspec_statement_info_list_len / _get / _free */
```

- An unknown location is an answer, not a failure (`located` is false): for messages in another language, and where the
  message names nothing that is found exactly once.
- `error_class` and `statement_class` are database-specs' names and can grow; treat an unknown class as `other`.
- A statement no rule knows has a NULL class and `UNKNOWN` facts. `DEPENDS` means that the words do not decide it
  (`CALL`, `EXECUTE`).

### Completion

Since ABI 0.10 ([ADR-0004](docs/adr/0004-code-completion-context-from-the-library-schema-from-the-client.md)). The
library says what fits at a cursor; the program fills in its own tables and columns, ranks and shows them. The library
never sees the schema.

```c
DbspecCompletion *c = NULL;                 /* sql: a script or a statement, complete or not; offset in bytes */
dbspec_profile_complete(session, sql, len, offset, &c);
DbspecCompletionInfo fits;
dbspec_completion_get(c, &fits);
if (fits.slots & DBSPEC_SLOT_RELATION)      /* FROM |: schemas, tables, and the CTEs of the statement */
    offer_tables(fits.qualifier);           /* the schema in FROM shop.|, else NULL */
if (fits.slots & DBSPEC_SLOT_COLUMN) {
    DbspecRelation r;                       /* o.|: the relation o names; else every one of fits.relation_count */
    if (fits.has_qualifier_relation) {
        dbspec_completion_relation(c, fits.qualifier_relation, &r);
        offer_columns(r.name);              /* r.has_columns: the statement names them (a CTE, a subquery) */
    }
}
if (fits.slots & DBSPEC_SLOT_FUNCTION) offer_functions();   /* dbspec_profile_functions, read once */
replace(fits.replace_start, fits.replace_end, choice);
dbspec_completion_free(c);
```

- `slots` is 0 where there is nothing to complete (in a string, comment, number, variable) and `DBSPEC_SLOT_UNKNOWN`
  where the rules do not know the position.
- `function` and `argument` are the call the cursor is in, for signature help; `dbspec_profile_functions_json` has the
  signatures. For calls with their own syntax (`TRIM`, `EXTRACT`) `dbspec_completion_parameter` gives the parameters.
- `dbspec_profile_functions` and `dbspec_profile_types` are the lists for the version. The bundle knows a function's
  kinds and documentation link only as of the newest version (MySQL 5.6 lists `AVG` as a window function, too).

### Queries

A query contract (`introspection.list-columns`, ...) returns the same columns on every engine. The library picks
the variant for the profile, quotes the inline parameters (names that cannot be placeholders: `DESCRIBE {{table}}`),
writes the placeholders in the driver's style and, where an engine has no catalog (Manticore: `DESCRIBE`), turns the
raw rows the caller fetched into the contract's:

```c
DbspecQuery *q = NULL;                      /* DBSPEC_STATUS_NO_VARIANT: a gap, or no such feature */
dbspec_profile_query(profile, "introspection.list-columns", &q);

DbspecParam params[] = {{"schema", "shop"}, {"table", "orders"}};
DbspecBoundQuery *b = NULL;                 /* libpq: NUMBERED "$"; libmariadb: POSITIONAL "?" */
dbspec_query_bind(q, params, 2, DBSPEC_PLACEHOLDER_KIND_NUMBERED, "$", &b);
run(conn, dbspec_bound_query_sql(b));       /* values for dbspec_bound_query_param_name(b, i), i < _count */
dbspec_bound_query_free(b);

/* dbspec_query_info_json: parameters, columns, whether the variant has a transform */
DbspecRows *rows = NULL;                    /* raw cells row by row, as text; NULL is SQL NULL */
dbspec_query_transform(q, params, 2, raw_columns, ncols, raw_cells, nrows, &rows);
/* dbspec_rows_len / _column_count / _column_name / _get (NULL, TEXT, INTEGER, BOOLEAN) / _free */
dbspec_query_free(q);
```

`dbspec_profile_quote_identifier` / `dbspec_profile_quote_string` quote for the profile's dialect and session
settings and fail with `DBSPEC_STATUS_INVALID_VALUE` rather than change a value the dialect cannot write. JSON forms:
`dbspec_query_render_json`, `dbspec_query_transform_json` (the format of `dbspecs show query --param --rows`). The
rules: database-specs' README, "Queries and templates".

### Operations

An operation (`ddl.add-column`, `session.cancel-query`, ...) is SQL the client generates. The library picks the
implementation for the profile and renders its statements: names and strings quoted for the dialect, optional parts
kept or dropped per parameter. Send the statements in order, each on its own:

```c
DbspecOperation *op = NULL;                 /* DBSPEC_STATUS_NO_VARIANT: not available for this server */
dbspec_profile_operation(profile, "ddl.add-column", &op);

DbspecParam params[] = {{"table", "shop.orders"}, {"column", "note"}, {"column_definition", "TEXT"}};
DbspecStatementList *sql = NULL;            /* booleans "true" / "false"; "" is not set */
if (dbspec_operation_render(op, params, 3, &sql) == DBSPEC_STATUS_OK)
    for (size_t i = 0; i < dbspec_statement_list_len(sql); i++)
        run(conn, dbspec_statement_list_get(sql, i));
dbspec_statement_list_free(sql);
dbspec_operation_free(op);
```

`dbspec_operation_method` tells a `PROTOCOL` implementation (a client library call such as `mysql_stmt_prepare`,
no SQL: rendering fails with `DBSPEC_STATUS_INVALID_ARGUMENT`) from `TEMPLATE` and `EMULATED` (several statements,
e.g. a table rebuild). `dbspec_operation_status` is `SUPPORTED` or `PARTIAL`; `dbspec_operation_info_json` has the
parameters, `requires`, `result_column` (where DDL text comes back), `transactional`, the caveats and the protocol
call. JSON form: `dbspec_operation_render_json` (the format of `dbspecs show operation --param`). The rules:
database-specs' README, "Queries and templates", "Operations".

### Conventions

- [`include/dbspec.h`](include/dbspec.h) is generated from `src/ffi.rs` by cbindgen and checked in.
- Builds: `libdbspec.so` / `dbspec.dll` / `libdbspec.dylib` (cdylib) and `libdbspec.a` (staticlib).
- Strings are UTF-8. Strings the library returns through `char **out` are freed with `dbspec_string_free`.
- Every fallible function returns a `DbspecStatus`; `dbspec_last_error()` has the message for this thread.
- `DbspecSpecs`, `DbspecProfile`, `DbspecQuery`, `DbspecOperation` and the lists, bound queries and rows the library returns are
  immutable and may be shared between threads.
- Offsets into SQL input are byte offsets into its UTF-8.

## Looking at the bundle: `dbspec-cli`

`cli/` is a small program over the Rust API that shows what the library answers, as text or (`--json`) as the
library's JSON. Its commands and flags follow `dbspecs show`, database-specs' reference, so the two can be put side
by side: `dbspecs show` is what database-specs resolves from its sources, `dbspec-cli` what this library makes of a
bundle (the one a program ships, too). It needs no Python.

```bash
cargo run -q -p dbspec-cli -- --help
cargo run -q -p dbspec-cli -- list query
cargo run -q -p dbspec-cli -- profile -e mariadb -v 10.5
cargo run -q -p dbspec-cli -- capability returning -e mariadb -v 10.5
cargo run -q -p dbspec-cli -- tokens -e mysql -v 8.4 --setting sql_mode=ANSI_QUOTES --sql 'SELECT "a"'
cargo run -q -p dbspec-cli -- split -e sqlserver -v 16 --file script.sql
cargo run -q -p dbspec-cli -- query list-columns -e postgresql -v 16 --param schema=public --param table=t
cargo run -q -p dbspec-cli -- operation rename-table -e mysql -v 8.0 --param table=a.b --param new_name=c
cargo run -q -p dbspec-cli -- detect mysql --answer '8.0.36-0ubuntu0.22.04.1'
```

The bundle is `--bundle FILE`, else `DBSPEC_BUNDLE`, else `db-specs.json` next to the program, else the one
`scripts/build-bundle.sh` builds in this tree. Exit codes: 0 ok, 1 bundle not loadable, 2 bad input, 3 no variant for
the engine and version. The program is not part of the releases (ADR-0003 lists what they carry).

## Development

Needs a Rust toolchain and [uv](https://docs.astral.sh/uv/) (to build the bundle from the submodule).

```bash
git submodule update --init          # vendor/database-specs, pinned
scripts/build-bundle.sh              # -> vendor/database-specs/dist/db-specs.json
scripts/move-database-specs.sh [REV] # move the pin (default origin/main): bundle, fixtures, all tests
cargo test                           # unit tests, bundle and conformance tests, header check
scripts/c-smoke.sh                   # compile and run tests/c/smoke.c against the cdylib
scripts/pascal-test.sh               # Pascal binding tests (needs Free Pascal 3.2)
cargo run -q -p dbspec-cli -- --help   # what the library answers, as text or JSON (cli/)
DBSPEC_UPDATE_HEADER=1 cargo test --test header   # regenerate include/dbspec.h after changing src/ffi.rs
scripts/update-detection-fixtures.py ../database-specs   # detection cases from real servers (after dbspecs test)
scripts/update-profile-fixtures.py ../database-specs     # capability / keyword answers of dbspecs show
scripts/update-lexer-fixtures.py ../database-specs       # tokens / statements of dbspecs show tokens / split
scripts/update-highlight-fixtures.py ../database-specs   # token classes of dbspecs show highlight (context rules)
scripts/update-error-fixtures.py ../database-specs       # locations and classes of server errors (dbspecs show errors)
scripts/update-statement-fixtures.py ../database-specs   # statement classes and facts (dbspecs show statement)
scripts/update-completion-fixtures.py ../database-specs  # completion, functions, types (dbspecs show complete / ...)
scripts/update-query-fixtures.py ../database-specs       # queries, placeholders, transforms, quoting (reference)
scripts/update-operation-fixtures.py ../database-specs   # rendered operation statements of dbspecs show operation
cargo build --release --target x86_64-pc-windows-gnu   # Win64 (needs MinGW-w64)
scripts/package-release.py ...       # one release asset, with its checks (used by .github/workflows/release.yml)
```

A daily canary workflow (`.github/workflows/canary.yml`) runs `scripts/move-database-specs.sh` against
database-specs' main: when it fails, database-specs has something the library does not implement yet.

Decisions are recorded in [docs/adr](docs/adr/README.md); what comes next is in [docs/roadmap.md](docs/roadmap.md).

## License

[MPL-2.0](LICENSE). database-specs, whose bundle this library reads, is MIT.
