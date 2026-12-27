#!/usr/bin/env bash
# Moves vendor/database-specs to another commit and runs everything that depends on it: the bundle, the
# conformance fixtures generated from database-specs' reference, and the tests. Commits nothing.
#
# Usage: scripts/move-database-specs.sh [REV] [--verification DIR] [--no-test]
#   REV               commit, tag or branch of database-specs (default: origin/main)
#   --verification D  also regenerate tests/fixtures/detection.json from D/dist/verification, a database-specs
#                     checkout at REV where `dbspecs test --extended` has run (detection cases are real server
#                     answers and cannot be produced without servers; without this option they stay as they are)
#   --no-test         stop after regenerating the fixtures
#
# Exit status: 0 when everything passes, 1 when a test fails or the bundle's format_version is not supported.
# The daily canary job in .github/workflows/canary.yml runs this against database-specs' main.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=origin/main
verification=""
run_tests=1
while [ $# -gt 0 ]; do
  case "$1" in
    --verification) verification="$2"; shift 2 ;;
    --no-test) run_tests=0; shift ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) rev="$1"; shift ;;
  esac
done

sub=vendor/database-specs
if [ -n "$(git status --porcelain -- tests/fixtures)" ]; then
  echo "tests/fixtures has uncommitted changes; commit or discard them first" >&2
  exit 2
fi

git submodule update --init "$sub"
old=$(git ls-tree HEAD "$sub" | awk '{print $3}')
if [ "$(git -C "$sub" rev-parse --is-shallow-repository)" = true ]; then
  git -C "$sub" fetch --quiet --unshallow origin
fi
git -C "$sub" fetch --quiet origin
new=$(git -C "$sub" rev-parse --verify "$rev^{commit}")
git -C "$sub" checkout --quiet --detach "$new"
# Stage the new pin: build-bundle.sh and `git submodule update` reset the submodule to the staged commit.
git add "$sub"

echo "== database-specs ${old:0:7} -> ${new:0:7}"
git -C "$sub" log --oneline "$old..$new" | sed 's/^/   /'
if [ "$old" = "$new" ]; then
  echo "   (already at this commit)"
fi

old_format=$(git -C "$sub" show "$old:tooling/dbspecs/build.py" | sed -n 's/^FORMAT_VERSION = //p')
new_format=$(sed -n 's/^FORMAT_VERSION = //p' "$sub/tooling/dbspecs/build.py")
supported=$(sed -n 's/^pub const SUPPORTED_FORMAT_VERSIONS: &\[u64\] = &\[\(.*\)\];/\1/p' src/specs.rs)
echo "== format_version $old_format -> $new_format (library supports: $supported)"
format_ok=1
if ! grep -qE "(^|[ ,])$new_format([ ,]|$)" <<<"$supported"; then
  format_ok=0
  echo "   NOT SUPPORTED: implement the BUNDLE-FORMAT.md entries below, then add $new_format to" \
       "SUPPORTED_FORMAT_VERSIONS in src/specs.rs"
fi

changes=$(git -C "$sub" diff "$old" "$new" -- BUNDLE-FORMAT.md | sed -n 's/^+\(.*\)/\1/p' | grep -v '^++' || true)
if [ -n "$changes" ]; then
  echo "== BUNDLE-FORMAT.md, added since ${old:0:7} (implement these first):"
  sed 's/^/   /' <<<"$changes"
else
  echo "== BUNDLE-FORMAT.md: no new entries"
fi

echo "== bundle"
scripts/build-bundle.sh

if [ "$format_ok" = 0 ]; then
  echo "== stopping: the library cannot load format_version $new_format" >&2
  exit 1
fi

echo "== fixtures"
for kind in profile lexer highlight query operation error statement completion; do
  "scripts/update-$kind-fixtures.py" "$sub"
done
if [ -n "$verification" ]; then
  verification_rev=$(git -C "$verification" rev-parse HEAD)
  if [ "$verification_rev" != "$new" ]; then
    echo "   warning: $verification is at ${verification_rev:0:7}, not ${new:0:7}" >&2
  fi
  scripts/update-detection-fixtures.py "$verification"
else
  echo "   detection.json kept (real server answers; regenerate with --verification after dbspecs test)"
fi
git diff --stat -- tests/fixtures | sed 's/^/   /'

[ "$run_tests" = 1 ] || exit 0

status=0
echo "== cargo test"
cargo test --quiet || status=1
echo "== C smoke test"
scripts/c-smoke.sh || status=1
if command -v fpc >/dev/null; then
  echo "== Pascal binding tests"
  scripts/pascal-test.sh || status=1
else
  echo "== Pascal binding tests skipped (no fpc)"
fi

if [ "$status" = 0 ]; then
  echo "== all checks pass at database-specs ${new:0:7}; review the fixture diff and commit the pin with it"
else
  echo "== checks fail at database-specs ${new:0:7}: the library does not match the new reference yet" >&2
fi
exit "$status"
