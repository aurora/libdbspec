//! Conformance: server error locations and classes compared with database-specs' reference (`dbspecs show errors`,
//! recorded in `tests/fixtures/errors.json` by `scripts/update-error-fixtures.py`, from errors real servers sent and
//! messages made from the rules).

mod common;

use std::collections::BTreeMap;

use dbspec::{ServerError, Specs};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
struct Fixture {
    sql: Vec<String>,
    messages: Vec<String>,
    locations: Vec<Locations>,
    classes: Vec<Classes>,
}

/// sql, code, message, position, line, answer (`null`, `[rule]` or `[rule, start, end, hint]`).
type LocationCase = (
    usize,
    Option<String>,
    Option<usize>,
    Option<u32>,
    Option<u32>,
    Option<Vec<Value>>,
);

#[derive(Deserialize)]
struct Locations {
    engine: String,
    version: String,
    settings: BTreeMap<String, String>,
    cases: Vec<LocationCase>,
}

/// code, message, severity, answer.
type ClassCase = (
    Option<String>,
    Option<usize>,
    Option<u32>,
    Map<String, Value>,
);

#[derive(Deserialize)]
struct Classes {
    engine: String,
    version: String,
    cases: Vec<ClassCase>,
}

fn load() -> (Specs, Fixture) {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/errors.json");
    let fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    (specs, fixture)
}

fn report(failures: &[String], cases: usize) {
    assert!(
        failures.is_empty(),
        "{} of {cases} cases differ (first 10):\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
}

#[test]
fn locations_match_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    let mut cases = 0;
    for group in &fixture.locations {
        let mut profile = specs
            .profile(&group.engine, group.version.parse().unwrap())
            .unwrap();
        for (name, value) in &group.settings {
            profile = profile.with_setting(name, value);
        }
        for (sql, code, message, position, line, expected) in &group.cases {
            cases += 1;
            let sql = &fixture.sql[*sql];
            let error = ServerError {
                code: code.as_deref(),
                message: message.map(|m| fixture.messages[m].as_str()),
                position: *position,
                line: *line,
                severity: None,
            };
            let got = profile
                .locate_error(sql, &error)
                .unwrap()
                .map(|l| match l.range {
                    None => vec![json!(l.rule)],
                    Some((start, end)) => {
                        vec![json!(l.rule), json!(start), json!(end), json!(l.hint)]
                    }
                });
            if got != *expected {
                failures.push(format!(
                    "{} {} {sql:?} {error:?}\n    library {got:?}\n    reference {expected:?}",
                    group.engine, group.version
                ));
            }
        }
    }
    report(&failures, cases);
}

#[test]
fn classes_match_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    let mut cases = 0;
    for group in &fixture.classes {
        let profile = specs
            .profile(&group.engine, group.version.parse().unwrap())
            .unwrap();
        for (code, message, severity, expected) in &group.cases {
            cases += 1;
            let error = ServerError {
                code: code.as_deref(),
                message: message.map(|m| fixture.messages[m].as_str()),
                severity: *severity,
                ..ServerError::default()
            };
            let got: Map<String, Value> =
                serde_json::from_str(&profile.error_info_json(&error)).unwrap();
            if got != *expected {
                failures.push(format!(
                    "{} {} {error:?}\n    library {got:?}\n    reference {expected:?}",
                    group.engine, group.version
                ));
            }
        }
    }
    report(&failures, cases);
}
