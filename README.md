# libdbspec

A Rust library with a stable C ABI that reads the bundle of
[database-specs](https://github.com/aurora/database-specs) (`db-specs.json`) and answers questions about
SQL engines from it: which engine and version a server is, what it supports, how its SQL is tokenized.
It holds no database facts of its own; a new engine or version is a change to database-specs only.

Status: early. The ABI is `0.x` and not stable yet. What exists: loading the bundle (format version
check), the ABI basics (status codes, per-thread error messages, string ownership, no panics across the
boundary), engine detection, and per server a profile with capability and keyword lookup. Next: the
lexer (slice 1 in
[ADR-0001](docs/adr/0001-rust-library-with-c-abi-over-the-database-specs-bundle.md)).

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

### Conventions

- [`include/dbspec.h`](include/dbspec.h) is generated from `src/ffi.rs` by cbindgen and checked in.
- Builds: `libdbspec.so` / `dbspec.dll` / `libdbspec.dylib` (cdylib) and `libdbspec.a` (staticlib).
- Strings are UTF-8. Strings the library returns through `char **out` are freed with `dbspec_string_free`.
- Every fallible function returns a `DbspecStatus`; `dbspec_last_error()` has the message for this thread.
- `DbspecSpecs` and `DbspecProfile` handles are immutable and may be shared between threads.

## Development

Needs a Rust toolchain and [uv](https://docs.astral.sh/uv/) (to build the bundle from the submodule).

```bash
git submodule update --init          # vendor/database-specs, pinned
scripts/build-bundle.sh              # -> vendor/database-specs/dist/db-specs.json
cargo test                           # unit tests, bundle and conformance tests, header check
scripts/c-smoke.sh                   # compile and run tests/c/smoke.c against the cdylib
DBSPEC_UPDATE_HEADER=1 cargo test --test header   # regenerate include/dbspec.h after changing src/ffi.rs
scripts/update-detection-fixtures.py ../database-specs   # detection cases from real servers (after dbspecs test)
scripts/update-profile-fixtures.py ../database-specs     # capability / keyword answers of dbspecs show
cargo build --release --target x86_64-pc-windows-gnu   # Win64 (needs MinGW-w64)
```

Decisions are recorded in [docs/adr](docs/adr/README.md).

## License

[MPL-2.0](LICENSE). database-specs, whose bundle this library reads, is MIT.
