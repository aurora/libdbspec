#!/usr/bin/env bash
# Compiles tests/c/smoke.c against include/dbspec.h and the debug cdylib, then runs it on the bundle.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build
bundle="${DBSPEC_BUNDLE:-vendor/database-specs/dist/db-specs.json}"
mkdir -p target/c-smoke
${CC:-cc} -std=c99 -Wall -Wextra -Werror -pedantic -Iinclude tests/c/smoke.c \
  -Ltarget/debug -ldbspec -Wl,-rpath,"$PWD/target/debug" -o target/c-smoke/smoke
target/c-smoke/smoke "$bundle"
