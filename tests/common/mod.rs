//! Shared by the integration tests: where the bundle is.

use std::path::{Path, PathBuf};

pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// `DBSPEC_BUNDLE`, or the bundle built from the submodule by `scripts/build-bundle.sh`.
pub fn bundle_path() -> PathBuf {
    let path = std::env::var_os("DBSPEC_BUNDLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join("vendor/database-specs/dist/db-specs.json"));
    assert!(
        path.is_file(),
        "bundle {} not found: run scripts/build-bundle.sh or set DBSPEC_BUNDLE",
        path.display()
    );
    path
}
