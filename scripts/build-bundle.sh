#!/usr/bin/env bash
# Builds the database-specs bundle from the pinned submodule into vendor/database-specs/dist/db-specs.json,
# which the integration tests read. Needs uv (https://docs.astral.sh/uv/).
set -euo pipefail
cd "$(dirname "$0")/.."
git submodule update --init vendor/database-specs
uv run --project vendor/database-specs --directory vendor/database-specs dbspecs build
