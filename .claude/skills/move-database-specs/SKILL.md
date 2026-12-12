---
name: move-database-specs
description: Move libdbspec's vendor/database-specs submodule to a newer database-specs commit and bring the library, its fixtures and the bindings up to date. Use when the user asks to update, move or bump database-specs, when the canary workflow (.github/workflows/canary.yml) failed, or after database-specs gained a format change, engine, query, operation or lexing rule that libdbspec should pick up.
---

# Moving database-specs

The chain is database-specs (facts, `db-specs.json`) -> libdbspec (rules, C ABI) -> bindings (`bindings/<language>`)
-> consumers such as QueryMole (pinned to libdbspec releases). This skill covers the first two links; the bindings
follow the C ABI in the same commit.

## 1. Run the script

```bash
scripts/move-database-specs.sh [REV]        # default origin/main; add --verification DIR for detection cases
```

It stages the new pin, prints the commits and the `BUNDLE-FORMAT.md` lines added since the old pin, checks the
`format_version` against `SUPPORTED_FORMAT_VERSIONS`, builds the bundle, regenerates profiles / lexer / queries /
operations fixtures from the reference, and runs `cargo test`, the C smoke test and (with `fpc`) the Pascal tests.
It commits nothing. Report its outcome to the user before changing code.

- **All green:** only data changed. Show the fixture diff summary and the database-specs commits, then go to step 4.
- **Format not supported, or tests fail:** go to step 2.

## 2. Implement what the bundle can now express

Read every `BUNDLE-FORMAT.md` entry the script printed, and the README sections they point to (`vendor/database-specs/README.md`).
Then, in this order:

1. Implement each entry in `src/` following the reference (`uv run --project vendor/database-specs dbspecs show ... --json`).
   No engine names, versions or SQL in the logic: if the bundle cannot express something, it is a database-specs
   change, not a library change; stop and tell the user.
2. Add the new `format_version` to `SUPPORTED_FORMAT_VERSIONS` in `src/specs.rs` (drop old ones only if the entry says
   the old meaning is gone).
3. If a fixture script does not cover a new rule, extend the script (`scripts/update-*-fixtures.py`), never the
   fixture by hand, and regenerate.
4. If the C ABI changes: `src/ffi.rs` (every fallible function in `guard`, NULL out-pointers on failure, status values
   and existing signatures unchanged), bump `DBSPEC_ABI_VERSION_MINOR`, `DBSPEC_UPDATE_HEADER=1 cargo test --test header`,
   then `bindings/pascal/src/DbSpec.Native.pas` (declaration, export table, constants, ABI minor; `tests/pascal_binding.rs`
   checks it) and the object API in `bindings/pascal/src/DbSpec.pas` with a test in `bindings/pascal/tests`.
   Extend `tests/c/smoke.c` and the README for new functions.
5. Re-run `scripts/move-database-specs.sh REV` (same REV) until it is green, plus
   `cargo fmt && cargo clippy --all-targets -- -D warnings`.

Free Pascal is not on the host; if `fpc` is missing, run the Pascal tests in the `freepascal` container:
`cargo build && podman start freepascal && podman exec -w "$PWD" freepascal scripts/pascal-test.sh` (without cargo
the script uses the library built on the host).

## 3. Detection cases

`tests/fixtures/detection.json` holds real server answers from database-specs' `dist/verification`. Regenerate it
only from a database-specs checkout at the same commit where `dbspecs test --extended` has run
(`--verification DIR`). The user's main checkout `../database-specs` belongs to other sessions: never run tests or
change branches there; use a separate worktree if a test run is needed, one `dbspecs test` per checkout at a time.

## 4. Commit (only when the user says so)

One commit with the pin, the fixtures and any library / binding changes:

- data only: `Move database-specs to <short sha>`
- with format work: a subject naming the feature (e.g. `Add query contracts: ...`), with the pin move in the body.

End the message with the session's attribution line. Push only when asked.

## 5. Downstream

If the C ABI or the Pascal binding changed, tell the user that consumers pinned to a libdbspec release (QueryMole,
`third_party/libdbspec`) need a new release and a new pin; do not touch their repositories from here.
