//! Conformance: tokens and statement splitting compared with database-specs' reference lexer (`dbspecs show
//! tokens` / `split`, recorded as hashes in `tests/fixtures/lexer.json` by `scripts/update-lexer-fixtures.py`).

mod common;

use std::collections::BTreeMap;

use dbspec::{Specs, SplitOptions, Version};
use serde::Deserialize;
use serde_json::{Map, Value};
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

/// The JSON forms without the text fields, canonical (sorted keys, compact), as the generator hashes them.
fn digest(tokens_json: &str, split_json: &str, whole_json: &str) -> String {
    let strip = |json: &str| -> Value {
        let items: Vec<Value> = serde_json::from_str(json).unwrap();
        Value::Array(
            items
                .into_iter()
                .map(|mut item| {
                    item.as_object_mut().unwrap().remove("text");
                    item
                })
                .collect(),
        )
    };
    let mut answer = Map::new();
    answer.insert("tokens".into(), strip(tokens_json));
    answer.insert("units".into(), strip(split_json));
    answer.insert("whole".into(), strip(whole_json));
    let canonical = Value::Object(answer).to_string();
    let hash = Sha256::digest(canonical.as_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[test]
fn tokens_and_units_match_the_reference() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/lexer.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    let mut failures = Vec::new();
    let mut cases = 0;
    let whole = SplitOptions {
        whole_executable_comments: true,
        ..SplitOptions::default()
    };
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
            let got = digest(
                &profile.tokens_json(sql).unwrap(),
                &profile.split_json(sql).unwrap(),
                &profile.split_json_with(sql, whole).unwrap(),
            );
            if &got != expected {
                let settings: String = variant
                    .settings
                    .iter()
                    .map(|(k, v)| format!(" --setting {k}={v}"))
                    .collect();
                failures.push(format!(
                    "{} {}{settings}: {sql:?}\n    compare with: dbspecs show tokens -e {} -v {}{settings} --json --sql ...\n    library: {}",
                    variant.engine,
                    variant.version,
                    variant.engine,
                    variant.version,
                    profile.tokens_json(sql).unwrap()
                ));
            }
        }
    }
    let shown: Vec<&String> = failures.iter().take(10).collect();
    assert!(
        failures.is_empty(),
        "{} of {cases} cases differ (first 10):\n{}",
        failures.len(),
        shown
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
