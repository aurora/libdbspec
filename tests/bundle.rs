//! Tests against the real bundle built from the pinned database-specs submodule.
//!
//! Build it first with `scripts/build-bundle.sh`, or point `DBSPEC_BUNDLE` at a `db-specs.json`.

use std::path::{Path, PathBuf};

use dbspec::{SUPPORTED_FORMAT_VERSIONS, Specs};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn bundle_path() -> PathBuf {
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

#[test]
fn loads_the_bundle() {
    let specs = Specs::from_path(bundle_path()).expect("bundle loads");
    assert!(SUPPORTED_FORMAT_VERSIONS.contains(&specs.format_version()));
}

/// Every engine file in the submodule is an engine of the bundle, and nothing else is.
#[test]
fn engine_ids_match_the_engine_files() {
    let specs = Specs::from_path(bundle_path()).expect("bundle loads");
    let engines_dir = root().join("vendor/database-specs/engines");
    if !engines_dir.is_dir() {
        return; // DBSPEC_BUNDLE without the submodule: nothing to compare with
    }
    let mut expected: Vec<String> = std::fs::read_dir(engines_dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension()? == "yaml").then(|| path.file_stem()?.to_str().map(str::to_owned))?
        })
        .collect();
    expected.sort();
    assert!(!expected.is_empty());
    assert_eq!(specs.engine_ids(), expected);
}
