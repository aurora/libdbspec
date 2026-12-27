//! Conformance: statement classification compared with database-specs' reference (`dbspecs show statement`, recorded
//! as hashes in `tests/fixtures/statements.json` by `scripts/update-statement-fixtures.py`).

mod common;

use dbspec::Specs;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Fixture {
    sql: Vec<String>,
    variants: Vec<Variant>,
}

#[derive(Deserialize)]
struct Variant {
    engine: String,
    version: String,
    hashes: Vec<(usize, String)>,
}

#[test]
fn statements_match_the_reference() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/statements.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    let mut failures = Vec::new();
    let mut cases = 0;
    for variant in &fixture.variants {
        let profile = specs
            .profile(&variant.engine, variant.version.parse().unwrap())
            .unwrap();
        for (idx, expected) in &variant.hashes {
            cases += 1;
            let sql = &fixture.sql[*idx];
            // Sorted keys, compact: the canonical form the generator hashes.
            let json = profile.classify_json(sql).unwrap();
            let hash = Sha256::digest(json.as_bytes());
            let got: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
            if got != *expected {
                failures.push(format!(
                    "{} {}: {sql:?}\n    compare with: dbspecs show statement -e {} -v {} --json --sql ...\n    library: {json}",
                    variant.engine, variant.version, variant.engine, variant.version
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {cases} cases differ (first 10):\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
}
