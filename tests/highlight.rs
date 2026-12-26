//! Conformance: token classes compared with database-specs' reference (`dbspecs show highlight`, context rules
//! included; recorded as hashes in `tests/fixtures/highlight.json` by `scripts/update-highlight-fixtures.py`).

mod common;

use std::collections::BTreeMap;

use dbspec::{Specs, Version};
use serde::Deserialize;
use serde_json::Value;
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
    settings: BTreeMap<String, String>,
    hashes: Vec<(usize, String)>,
}

fn version(text: &str) -> Version {
    let p: Vec<u32> = text.split('.').map(|p| p.parse().unwrap()).collect();
    Version::new(p[0], p[1], p[2])
}

/// The JSON form without the text fields, canonical (sorted keys, compact), as the generator hashes it.
fn digest(json: &str) -> String {
    let items: Vec<Value> = serde_json::from_str(json).unwrap();
    let stripped: Vec<Value> = items
        .into_iter()
        .map(|mut item| {
            item.as_object_mut().unwrap().remove("text");
            item
        })
        .collect();
    let canonical = Value::Array(stripped).to_string();
    let hash = Sha256::digest(canonical.as_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[test]
fn classes_match_the_reference() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/highlight.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    let mut failures = Vec::new();
    let mut cases = 0;
    for variant in &fixture.variants {
        let mut profile = specs
            .profile(&variant.engine, version(&variant.version))
            .expect("engine in bundle");
        for (name, value) in &variant.settings {
            profile = profile.with_setting(name, value);
        }
        for (idx, expected) in &variant.hashes {
            cases += 1;
            let sql = &fixture.sql[*idx];
            let json = profile.highlight_json(sql).unwrap();
            if &digest(&json) != expected {
                let settings: String = variant
                    .settings
                    .iter()
                    .map(|(k, v)| format!(" --setting {k}={v}"))
                    .collect();
                failures.push(format!(
                    "{} {}{settings}: {sql:?}\n    compare with: dbspecs show highlight -e {} -v {}{settings} --json --sql ...\n    library: {json}",
                    variant.engine, variant.version, variant.engine, variant.version
                ));
            }
        }
    }
    let shown: Vec<&str> = failures.iter().take(10).map(String::as_str).collect();
    assert!(
        failures.is_empty(),
        "{} of {cases} cases differ (first 10):\n{}",
        failures.len(),
        shown.join("\n")
    );
}
