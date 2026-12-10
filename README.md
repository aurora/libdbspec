# libdbspec

A Rust library with a stable C ABI that reads the bundle of
[database-specs](https://github.com/aurora/database-specs) (`db-specs.json`) and answers questions about
SQL engines from it: which engine and version a server is, what it supports, how its SQL is tokenized.
It holds no database facts of its own; a new engine or version is a change to database-specs only.

Status: early. The ABI is `0.x` and not stable yet. What exists: loading the bundle (format version
check), the ABI basics (status codes, per-thread error messages, string ownership, no panics across the
boundary). Next: engine detection, profiles, capabilities, keywords, lexer (slice 1 in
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

- [`include/dbspec.h`](include/dbspec.h) is generated from `src/ffi.rs` by cbindgen and checked in.
- Builds: `libdbspec.so` / `dbspec.dll` / `libdbspec.dylib` (cdylib) and `libdbspec.a` (staticlib).
- Strings are UTF-8. Strings the library returns through `char **out` are freed with `dbspec_string_free`.
- Every fallible function returns a `DbspecStatus`; `dbspec_last_error()` has the message for this thread.
- A `DbspecSpecs` handle is immutable and may be shared between threads.

## Development

Needs a Rust toolchain and [uv](https://docs.astral.sh/uv/) (to build the bundle from the submodule).

```bash
git submodule update --init          # vendor/database-specs, pinned
scripts/build-bundle.sh              # -> vendor/database-specs/dist/db-specs.json
cargo test                           # unit tests, bundle tests, header check
scripts/c-smoke.sh                   # compile and run tests/c/smoke.c against the cdylib
DBSPEC_UPDATE_HEADER=1 cargo test --test header   # regenerate include/dbspec.h after changing src/ffi.rs
cargo build --release --target x86_64-pc-windows-gnu   # Win64 (needs MinGW-w64)
```

Decisions are recorded in [docs/adr](docs/adr/README.md).

## License

[MPL-2.0](LICENSE). database-specs, whose bundle this library reads, is MIT.
