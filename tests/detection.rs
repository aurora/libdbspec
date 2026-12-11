//! Conformance: detection replayed on what real servers answered in database-specs' `dbspecs test`
//! (`tests/fixtures/detection.json`, written by `scripts/update-detection-fixtures.py`).

mod common;

use std::collections::{BTreeSet, HashMap};

use dbspec::{DetectionQuery, Specs};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    target: String,
    protocol: String,
    texts: Vec<Answer>,
    engine: String,
    version: String,
}

#[derive(Deserialize)]
struct Answer {
    query: Option<String>,
    text: Option<String>,
}

fn load() -> (Specs, Fixture) {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/detection.json");
    let fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    (specs, fixture)
}

#[test]
fn every_target_is_detected_as_its_engine_and_version() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    for case in &fixture.cases {
        let queries: Vec<Option<&str>> = specs
            .detection_queries(&case.protocol)
            .expect("protocol in bundle")
            .into_iter()
            .map(DetectionQuery::sql)
            .collect();
        let recorded: Vec<Option<&str>> = case.texts.iter().map(|a| a.query.as_deref()).collect();
        if queries != recorded {
            failures.push(format!(
                "{}: the bundle asks {queries:?}, the fixture recorded {recorded:?} \
                 (regenerate with scripts/update-detection-fixtures.py)",
                case.target
            ));
            continue;
        }
        let answers: HashMap<Option<&str>, Option<&str>> = case
            .texts
            .iter()
            .map(|a| (a.query.as_deref(), a.text.as_deref()))
            .collect();
        let found = specs
            .detect(&case.protocol, |q| answers[&q.sql()].map(str::to_owned))
            .expect("detect");
        let got = found.map(|d| format!("{} {}", d.engine, d.version));
        let expected = format!("{} {}", case.engine, case.version);
        if got.as_deref() != Some(expected.as_str()) {
            failures.push(format!(
                "{}: detected {got:?}, expected {expected}",
                case.target
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases:\n{}",
        failures.len(),
        fixture.cases.len(),
        failures.join("\n")
    );
}

/// A new engine in database-specs needs a test target there, and then fixtures here.
#[test]
fn every_engine_has_cases() {
    let (specs, fixture) = load();
    let covered: BTreeSet<&str> = fixture.cases.iter().map(|c| c.engine.as_str()).collect();
    let missing: Vec<&str> = specs
        .engine_ids()
        .into_iter()
        .filter(|id| !covered.contains(id))
        .collect();
    assert!(missing.is_empty(), "no detection cases for {missing:?}");
}
