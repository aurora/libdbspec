//! Conformance: completion at a cursor and the function and type lists compared with database-specs' reference
//! (`dbspecs show complete` / `functions` / `types`, recorded as hashes in `tests/fixtures/completion.json` by
//! `scripts/update-completion-fixtures.py`).

mod common;

use dbspec::Specs;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Fixture {
    sql: Vec<String>,
    variants: Vec<Variant>,
    catalogs: Vec<Catalog>,
}

#[derive(Deserialize)]
struct Variant {
    engine: String,
    version: String,
    /// Text, byte offset, hash.
    cases: Vec<(usize, usize, String)>,
}

#[derive(Deserialize)]
struct Catalog {
    engine: String,
    version: String,
    functions: String,
    types: String,
    /// Functions the bundle describes only as the newest version has them.
    skip: Vec<String>,
    type_count: usize,
}

fn load() -> (Specs, Fixture) {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/completion.json");
    let fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    (specs, fixture)
}

/// Sorted keys, compact: the canonical form the generator hashes.
fn digest(value: &Value) -> String {
    let hash = Sha256::digest(value.to_string().as_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Signatures are compared in any order.
fn sort_signatures(value: &mut Value) {
    if let Some(list) = value.get_mut("signatures").and_then(Value::as_array_mut) {
        list.sort_by_key(Value::to_string);
    }
}

#[test]
fn completions_match_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    let mut cases = 0;
    for variant in &fixture.variants {
        let profile = specs
            .profile(&variant.engine, variant.version.parse().unwrap())
            .unwrap();
        for (idx, offset, expected) in &variant.cases {
            cases += 1;
            let sql = &fixture.sql[*idx];
            let json = profile.complete_json(sql, *offset).unwrap();
            let mut answer: Value = serde_json::from_str(&json).unwrap();
            sort_signatures(&mut answer["signature"]);
            if digest(&answer) != *expected {
                let (before, after) = sql.split_at(*offset);
                failures.push(format!(
                    "{} {}: {before}\u{a6}{after}\n    compare with: dbspecs show complete -e {} -v {} --json --sql ...\n    library: {json}",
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

#[test]
fn functions_and_types_match_the_reference() {
    let (specs, fixture) = load();
    for c in &fixture.catalogs {
        let profile = specs
            .profile(&c.engine, c.version.parse().unwrap())
            .unwrap();
        let mut functions: Value = serde_json::from_str(&profile.functions_json(None)).unwrap();
        let list = functions.as_array_mut().unwrap();
        list.retain(|f| !c.skip.iter().any(|s| f["name"] == s.as_str()));
        for f in list {
            // The bundle has these of the newest version only.
            f.as_object_mut().unwrap().remove("docs");
            f.as_object_mut().unwrap().remove("kinds");
            sort_signatures(f);
        }
        let mut types: Value = serde_json::from_str(&profile.types_json()).unwrap();
        for t in types.as_array_mut().unwrap() {
            for s in t["spellings"].as_array_mut().unwrap() {
                if s.get("strict") == Some(&Value::Bool(false)) {
                    s.as_object_mut().unwrap().remove("strict");
                }
            }
        }
        let at = format!("{} {}", c.engine, c.version);
        assert_eq!(digest(&functions), c.functions, "functions of {at}");
        assert_eq!(
            types.as_array().unwrap().len(),
            c.type_count,
            "types of {at}"
        );
        assert_eq!(digest(&types), c.types, "types of {at}");
    }
}
