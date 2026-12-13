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
x64, glibc 2.28 or newer), `dbspec.dll` with its import library (Windows x64, MinGW, no runtime DLLs), the header,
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
    send(conn, script + u.start, u.end - u.start, u.has_repeat ? u.repeat : 1);
}
dbspec_unit_list_free(units);

DbspecTokenList *tokens = NULL;             /* for highlighting: kind, byte offsets, sub-kind */
dbspec_profile_tokens(session, text, strlen(text), &tokens);
/* dbspec_token_list_len / dbspec_token_list_get / dbspec_token_list_free */
```

The lexer never fails on SQL: an unterminated string or comment runs to the end of the input and is flagged.
Input must be UTF-8. JSON forms: `dbspec_profile_tokens_json`, `dbspec_profile_split_json` (the format of
`dbspecs show tokens` / `split`). The rules (blocks such as `BEGIN ATOMIC ... END`, executable comments, `DELIMITER`,
`GO`) come from the bundle: database-specs' README, "Lexing and splitting";
[ADR-0002](docs/adr/0002-lexer-from-a-machine-readable-lexical-spec.md).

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

## Development

Needs a Rust toolchain and [uv](https://docs.astral.sh/uv/) (to build the bundle from the submodule).

```bash
git submodule update --init          # vendor/database-specs, pinned
scripts/build-bundle.sh              # -> vendor/database-specs/dist/db-specs.json
scripts/move-database-specs.sh [REV] # move the pin (default origin/main): bundle, fixtures, all tests
cargo test                           # unit tests, bundle and conformance tests, header check
scripts/c-smoke.sh                   # compile and run tests/c/smoke.c against the cdylib
scripts/pascal-test.sh               # Pascal binding tests (needs Free Pascal 3.2)
DBSPEC_UPDATE_HEADER=1 cargo test --test header   # regenerate include/dbspec.h after changing src/ffi.rs
scripts/update-detection-fixtures.py ../database-specs   # detection cases from real servers (after dbspecs test)
scripts/update-profile-fixtures.py ../database-specs     # capability / keyword answers of dbspecs show
scripts/update-lexer-fixtures.py ../database-specs       # tokens / statements of dbspecs show tokens / split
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
