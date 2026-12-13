#!/usr/bin/env bash
# Compiles tests/c/smoke.c against include/dbspec.h and the debug cdylib, then runs it on the bundle.
# Linux / macOS, and Windows in Git Bash with MinGW gcc (the DLL is found through PATH there).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build
bundle="${DBSPEC_BUNDLE:-vendor/database-specs/dist/db-specs.json}"
mkdir -p target/c-smoke
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) link=(); export PATH="$PWD/target/debug:$PATH"; cc="${CC:-gcc}" ;;
  *) link=(-Wl,-rpath,"$PWD/target/debug"); cc="${CC:-cc}" ;;
esac
"$cc" -std=c99 -Wall -Wextra -Werror -pedantic -Iinclude tests/c/smoke.c \
  -Ltarget/debug -ldbspec "${link[@]}" -o target/c-smoke/smoke
target/c-smoke/smoke "$bundle"
