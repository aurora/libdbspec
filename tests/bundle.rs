//! Tests against the real bundle built from the pinned database-specs submodule.
//!
//! Build it first with `scripts/build-bundle.sh`, or point `DBSPEC_BUNDLE` at a `db-specs.json`.

mod common;

use common::{bundle_path, root};
use dbspec::{SUPPORTED_FORMAT_VERSIONS, Specs};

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
