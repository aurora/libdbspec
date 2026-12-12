//! Conformance: operation implementations and their rendered statements compared with database-specs' reference
//! (`dbspecs show operation --param --json`), recorded in `tests/fixtures/operations.json` by
//! `scripts/update-operation-fixtures.py`.

mod common;

use std::collections::BTreeMap;

use dbspec::{Error, Specs, Version};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    sql: Vec<String>,
    params: Vec<BTreeMap<String, String>>,
    operations: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    operation: String,
    engine: String,
    version: String,
    #[serde(default)]
    settings: BTreeMap<String, String>,
    #[serde(default)]
    no_variant: bool,
    /// [index into `params`, statements as indexes into `sql` or null for an error].
    #[serde(default)]
    renders: Vec<(usize, Option<Vec<usize>>)>,
}

fn version(text: &str) -> Version {
    let p: Vec<u32> = text.split('.').map(|p| p.parse().unwrap()).collect();
    Version::new(p[0], p[1], p[2])
}

#[test]
fn operations_match_the_reference() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/operations.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    let mut failures = Vec::new();
    let mut cases = 0;
    for case in &fixture.operations {
        let mut profile = specs
            .profile(&case.engine, version(&case.version))
            .expect("engine in bundle");
        for (name, value) in &case.settings {
            profile = profile.with_setting(name, value);
        }
        let label = format!(
            "{} {} {} {:?}",
            case.operation, case.engine, case.version, case.settings
        );
        cases += 1;
        let op = match profile.operation(&case.operation) {
            Err(Error::NoVariant(_)) if case.no_variant => continue,
            Err(e) => {
                failures.push(format!("{label}: {e}"));
                continue;
            }
            Ok(_) if case.no_variant => {
                failures.push(format!("{label}: available, the reference has none"));
                continue;
            }
            Ok(op) => op,
        };
        for (p, expected) in &case.renders {
            cases += 1;
            let params: Vec<(&str, &str)> = fixture.params[*p]
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let expected: Option<Vec<&str>> = expected
                .as_ref()
                .map(|e| e.iter().map(|i| fixture.sql[*i].as_str()).collect());
            match (op.render(&params), expected) {
                (Err(_), None) => {}
                (Err(e), Some(exp)) => {
                    failures.push(format!("{label} {params:?}: {e}, expected {exp:?}"))
                }
                (Ok(got), None) => failures.push(format!(
                    "{label} {params:?}: rendered {got:?}, the reference fails"
                )),
                (Ok(got), Some(exp)) if got != exp => failures.push(format!(
                    "{label} {params:?}:\n    got      {got:?}\n    expected {exp:?}"
                )),
                _ => {}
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

#[test]
fn every_operation_is_in_the_fixture() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/operations.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    for id in specs.operation_ids() {
        assert!(
            fixture.operations.iter().any(|c| c.operation == id),
            "operation {id} has no fixture cases: regenerate tests/fixtures/operations.json"
        );
    }
}
