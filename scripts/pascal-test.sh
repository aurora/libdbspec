#!/usr/bin/env bash
# Builds the debug cdylib and the FPCUnit suite of the Pascal binding (bindings/pascal), then runs it on the bundle.
# Needs Free Pascal 3.2 (fpc). Extra compiler options in FPC_OPTS; fpcunit arguments are passed on.
set -euo pipefail
cd "$(dirname "$0")/.."
# Without cargo (e.g. inside a Free Pascal container) the library built on the host is used.
if command -v cargo >/dev/null; then cargo build; fi
mkdir -p target/pascal/units
set -f   # keep '*' in FPC_OPTS for the compiler
# shellcheck disable=SC2086
fpc -Mdelphi -g -Sa -Cr -Fubindings/pascal/src -Fubindings/pascal/tests -FUtarget/pascal/units -FEtarget/pascal \
  ${FPC_OPTS:-} -vewn bindings/pascal/tests/DbSpecTests.lpr
set +f
case "$(uname -s)" in Darwin) library=libdbspec.dylib ;; *) library=libdbspec.so ;; esac
export DBSPEC_LIBRARY="$PWD/target/debug/$library"
export DBSPEC_BUNDLE="${DBSPEC_BUNDLE:-vendor/database-specs/dist/db-specs.json}"
target/pascal/DbSpecTests --all --format=plain "$@"
