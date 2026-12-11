//! Conformance: capability and keyword answers compared with database-specs' own resolver (`dbspecs show`,
//! recorded in `tests/fixtures/profiles.json` by `scripts/update-profile-fixtures.py`).

mod common;

use std::collections::BTreeMap;

use dbspec::{KeywordStatus, Specs, Version};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    engine: String,
    version: String,
    capabilities: BTreeMap<String, String>,
    keywords: Option<KeywordsCase>,
    words: BTreeMap<String, String>,
}

#[derive(Deserialize, PartialEq, Debug)]
struct KeywordsCase {
    version: String,
    exact: bool,
}

fn version(text: &str) -> Version {
    let p: Vec<u32> = text.split('.').map(|p| p.parse().unwrap()).collect();
    Version::new(p[0], p[1], p[2])
}

fn word_status(status: KeywordStatus) -> &'static str {
    match status {
        KeywordStatus::Reserved => "reserved",
        KeywordStatus::Nonreserved => "nonreserved",
        KeywordStatus::NotKeyword => "not_keyword",
        KeywordStatus::NotReserved => "not_reserved",
        KeywordStatus::Unknown => "unknown",
    }
}

#[test]
fn answers_match_dbspecs_show() {
    let specs = Specs::from_path(common::bundle_path()).expect("bundle loads");
    let path = common::root().join("tests/fixtures/profiles.json");
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("fixture JSON");
    let mut failures = Vec::new();
    for case in &fixture.cases {
        let at = format!("{} {}", case.engine, case.version);
        let profile = specs
            .profile(&case.engine, version(&case.version))
            .expect("engine in bundle");

        let ids: Vec<&str> = case.capabilities.keys().map(String::as_str).collect();
        if ids != specs.capability_ids() {
            failures.push(format!(
                "{at}: capabilities differ from the bundle's (regenerate with \
                 scripts/update-profile-fixtures.py)"
            ));
            continue;
        }
        for (id, expected) in &case.capabilities {
            let got = profile.capability(id).expect("capability").status.as_str();
            if got != expected {
                failures.push(format!("{at}: {id} is {got}, dbspecs show says {expected}"));
            }
        }

        let got = profile.keywords().map(|k| KeywordsCase {
            version: k.version().to_owned(),
            exact: k.exact(),
        });
        if got != case.keywords {
            failures.push(format!(
                "{at}: keyword list {got:?}, dbspecs show says {:?}",
                case.keywords
            ));
        }
        for (word, expected) in &case.words {
            let got = word_status(profile.keyword(word));
            if got != expected {
                failures.push(format!(
                    "{at}: {word:?} is {got}, dbspecs show says {expected}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences in {} cases:\n{}",
        failures.len(),
        fixture.cases.len(),
        failures.join("\n")
    );
}
