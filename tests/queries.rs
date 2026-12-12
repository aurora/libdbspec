//! Conformance: query variants, inline parameters, placeholders, transforms and quoting compared with
//! database-specs' reference (`dbspecs show query --param --rows`, `specs.quote_identifier` / `quote_literal`),
//! recorded in `tests/fixtures/queries.json` by `scripts/update-query-fixtures.py`.

mod common;

use std::collections::BTreeMap;

use dbspec::{Error, Profile, Specs, Version};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Fixture {
    sql: Vec<String>,
    values: Vec<String>,
    queries: Vec<QueryCase>,
    quoting: Vec<QuotingCase>,
    placeholder_sql: Vec<String>,
    placeholders: Vec<PlaceholderCase>,
}

#[derive(Deserialize)]
struct PlaceholderCase {
    engine: String,
    version: String,
    settings: BTreeMap<String, String>,
    /// Per text of `placeholder_sql`: [start, end, name].
    placeholders: Vec<Vec<(usize, usize, String)>>,
}

#[derive(Deserialize)]
struct QueryCase {
    query: String,
    engine: String,
    version: String,
    #[serde(default)]
    settings: BTreeMap<String, String>,
    #[serde(default)]
    no_variant: bool,
    #[serde(default)]
    params: BTreeMap<String, String>,
    rendered: Option<Value>,
    raw_rows: Option<Value>,
    rows: Option<Value>,
}

#[derive(Deserialize)]
struct QuotingCase {
    engine: String,
    version: String,
    settings: BTreeMap<String, String>,
    identifiers: Vec<Value>,
    strings: Vec<Value>,
}

fn version(text: &str) -> Version {
    let p: Vec<u32> = text.split('.').map(|p| p.parse().unwrap()).collect();
    Version::new(p[0], p[1], p[2])
}

fn load() -> (Specs, Fixture) {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/queries.json");
    let fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    (specs, fixture)
}

fn profile<'s>(
    specs: &'s Specs,
    engine: &str,
    v: &str,
    settings: &BTreeMap<String, String>,
) -> Profile<'s> {
    let mut profile = specs.profile(engine, version(v)).expect("engine in bundle");
    for (name, value) in settings {
        profile = profile.with_setting(name, value);
    }
    profile
}

fn is_error(v: &Value) -> bool {
    v.get("error").is_some()
}

fn report(failures: &[String], cases: usize) {
    let shown: Vec<&str> = failures.iter().take(10).map(String::as_str).collect();
    assert!(
        failures.is_empty(),
        "{} of {cases} cases differ (first 10):\n{}",
        failures.len(),
        shown.join("\n")
    );
}

#[test]
fn queries_match_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    for case in &fixture.queries {
        let profile = profile(&specs, &case.engine, &case.version, &case.settings);
        let label = format!(
            "{} {} {} {:?} {:?}",
            case.query, case.engine, case.version, case.settings, case.params
        );
        let query = match profile.query(&case.query) {
            Err(Error::NoVariant(_)) if case.no_variant => continue,
            Err(e) => {
                failures.push(format!("{label}: {e}"));
                continue;
            }
            Ok(_) if case.no_variant => {
                failures.push(format!("{label}: a variant, the reference has none"));
                continue;
            }
            Ok(q) => q,
        };
        let params: Vec<(&str, &str)> = case
            .params
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        if let Some(expected) = &case.rendered {
            match query.render(&params) {
                Ok(_) if is_error(expected) => {
                    failures.push(format!("{label}: rendered, the reference fails"))
                }
                Err(e) if !is_error(expected) => failures.push(format!("{label}: {e}")),
                Err(_) => {}
                Ok(got) => {
                    let mut expected = expected.clone();
                    let idx = expected["sql"].as_u64().unwrap() as usize;
                    expected["sql"] = Value::String(fixture.sql[idx].clone());
                    let got: Value = serde_json::from_str(&got.to_json()).unwrap();
                    if got != expected {
                        failures.push(format!(
                            "{label}:\n    got      {got}\n    expected {expected}"
                        ));
                    }
                }
            }
        }
        if let (Some(raw), Some(expected)) = (&case.raw_rows, &case.rows) {
            match query.transform_json(&params, &raw.to_string()) {
                Ok(_) if is_error(expected) => {
                    failures.push(format!("{label}: transformed {raw}, the reference fails"))
                }
                Err(e) if !is_error(expected) => failures.push(format!("{label}: {raw}: {e}")),
                Err(_) => {}
                Ok(got) => {
                    let got: Value = serde_json::from_str(&got).unwrap();
                    if &got != expected {
                        failures.push(format!(
                            "{label}: {raw}\n    got      {got}\n    expected {expected}"
                        ));
                    }
                }
            }
        }
    }
    report(&failures, fixture.queries.len());
}

#[test]
fn quoting_matches_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    let mut cases = 0;
    for case in &fixture.quoting {
        let profile = profile(&specs, &case.engine, &case.version, &case.settings);
        for (i, value) in fixture.values.iter().enumerate() {
            for (what, expected, got) in [
                (
                    "identifier",
                    &case.identifiers[i],
                    profile.quote_identifier(value),
                ),
                ("string", &case.strings[i], profile.quote_string(value)),
            ] {
                cases += 1;
                let ok = match (&got, expected) {
                    (Err(_), e) => is_error(e),
                    (Ok(g), Value::String(e)) => g == e,
                    _ => false,
                };
                if !ok {
                    failures.push(format!(
                        "{} {} {:?} {what} {value:?}: got {got:?}, expected {expected}",
                        case.engine, case.version, case.settings
                    ));
                }
            }
        }
    }
    report(&failures, cases);
}

#[test]
fn placeholders_match_the_reference() {
    let (specs, fixture) = load();
    let mut failures = Vec::new();
    let mut cases = 0;
    for case in &fixture.placeholders {
        let profile = profile(&specs, &case.engine, &case.version, &case.settings);
        for (sql, expected) in fixture.placeholder_sql.iter().zip(&case.placeholders) {
            cases += 1;
            let got: Vec<(usize, usize, String)> = profile
                .placeholders(sql)
                .unwrap()
                .into_iter()
                .map(|p| (p.start, p.end, p.name))
                .collect();
            if &got != expected {
                failures.push(format!(
                    "{} {} {:?} {sql:?}: got {got:?}, expected {expected:?}",
                    case.engine, case.version, case.settings
                ));
            }
        }
    }
    report(&failures, cases);
}
