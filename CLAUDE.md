# libdbspec

Rust library with a C ABI over the database-specs bundle (`vendor/database-specs`, git submodule).
Decisions: `docs/adr/` (ADR-0001 is the founding one). Plan: `docs/roadmap.md` (from QueryMole's
`docs/libdbspec-requests.md`). Content is written in English.

## Commands

```bash
scripts/build-bundle.sh                          # bundle from the pinned submodule (needs uv)
scripts/move-database-specs.sh [REV]             # move the pin, rebuild, regenerate fixtures, test (skill: /move-database-specs)
cargo test                                       # unit + bundle tests + header check
cargo fmt && cargo clippy --all-targets -- -D warnings
scripts/c-smoke.sh                               # C caller against the cdylib
scripts/pascal-test.sh                           # Pascal binding (bindings/pascal) tests, needs fpc
cargo run -q -p dbspec-cli -- profile -e mysql -v 8.0   # cli/: the library's answers as text / --json, like dbspecs show
DBSPEC_UPDATE_HEADER=1 cargo test --test header  # regenerate include/dbspec.h
scripts/update-detection-fixtures.py ../database-specs  # tests/fixtures/detection.json from dbspecs test results
scripts/update-profile-fixtures.py ../database-specs    # tests/fixtures/profiles.json from dbspecs show
scripts/update-lexer-fixtures.py ../database-specs      # tests/fixtures/lexer.json from dbspecs show tokens / split
scripts/update-highlight-fixtures.py ../database-specs  # tests/fixtures/highlight.json from dbspecs show highlight
scripts/update-error-fixtures.py ../database-specs      # tests/fixtures/errors.json from dbspecs show errors (--sent: server-errors.json)
scripts/update-statement-fixtures.py ../database-specs  # tests/fixtures/statements.json from dbspecs show statement
scripts/update-completion-fixtures.py ../database-specs # tests/fixtures/completion.json from dbspecs show complete / functions / types
scripts/update-query-fixtures.py ../database-specs      # tests/fixtures/queries.json from dbspecs show query / specs.py
scripts/update-operation-fixtures.py ../database-specs  # tests/fixtures/operations.json from dbspecs show operation
scripts/fetch-release.py DEST [--tag vX.Y.Z]     # a release's library and bundle, checked (consumers)
```

## Rules

- **No engine knowledge in code.** No engine name, version or SQL in the library's logic. If the bundle
  cannot express something, extend database-specs (schema, `BUNDLE-FORMAT.md`, `FORMAT_VERSION`), not this
  library.
- **Bundle only.** Read `db-specs.json`, never the YAML sources. Resolve facts with
  `uv run --project vendor/database-specs dbspecs show ... --json` when writing tests; that output is the
  reference the library must match.
- **Format versions:** `SUPPORTED_FORMAT_VERSIONS` in `src/specs.rs`. Moving the submodule to a newer
  database-specs commit: read its `BUNDLE-FORMAT.md` entries since the old commit and implement them first.
  `scripts/move-database-specs.sh` does the mechanical part and prints those entries; the `move-database-specs`
  skill is the whole procedure. The daily canary workflow runs the same script against database-specs' main.
- **C ABI** (`src/ffi.rs`): every fallible function returns `DbspecStatus` and runs its body in `guard`
  (catches panics, sets `dbspec_last_error`); out-pointers are set to NULL on failure; returned strings are
  freed with `dbspec_string_free`. Status values and existing signatures never change; new functions bump
  `DBSPEC_ABI_VERSION_MINOR`. Regenerate and commit `include/dbspec.h` with every ABI change.
- **Bindings** (`bindings/<language>/`) follow the header: an ABI change updates
  `bindings/pascal/src/DbSpec.Native.pas` (checked by `tests/pascal_binding.rs`) and the object API in `DbSpec.pas`.
  Bindings add no rules of their own; they convert and own handles. Pascal code is FPC 3.2 + Delphi compatible
  (`{$mode delphi}`, no generics or anonymous methods); Delphi is unverified.
- **Conformance data is generated, never written by hand.** `tests/fixtures/detection.json` comes from
  database-specs' `dist/verification` (what real servers answered in `dbspecs test`), `profiles.json`,
  `lexer.json`, `highlight.json`, `queries.json` and `operations.json` from its resolver, reference lexer, highlighter and query reference (`dbspecs show`,
  `specs.py`), `errors.json`, `statements.json` and `completion.json` from `dbspecs show errors` / `statement` / `complete`; `server-errors.json` holds errors
  real servers sent (`update-error-fixtures.py --sent`, from a checkout after `dbspecs test`). A new engine, target, query, operation, resolution, lexing, quoting or template rule there means: regenerate them
  here.
- **`cli/` (`dbspec-cli`)** only formats what the Rust API answers; a new library feature gets its command
  there (flags as in `dbspecs show`). No rules or facts of its own.
- Capabilities are four-valued (supported / partial / unsupported / unknown), never a boolean.
- **Releases** (ADR-0003): tag `vX.Y.Z` equal to `Cargo.toml`'s version, only after CI passed for the commit; new ABI
  functions raise the minor, data-only pin moves and fixes the patch. `.github/workflows/release.yml` builds, checks
  (glibc 2.28, DLL imports, macOS version and install name, no `verification` in the bundle) and publishes; started by hand it is a dry run. Tag and
  push only when the user says so.
