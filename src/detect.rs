//! Engine and version detection: database-specs' algorithm (README, "Engine detection").
//!
//! For each engine in the protocol's `detection_order` (or, without one, the protocol's only engines), take
//! the answer to the engine's `identification.version_query`, or the handshake's version text if it has
//! none. The first engine whose `version_pattern` matches is the server; groups 1-3 are its version, a
//! group that takes no part in the match counts as 0.
//!
//! The library runs no queries. [`Specs::detection_queries`] names them, the caller runs each one once and
//! hands the answers to [`Specs::detect`].

use std::fmt;

use crate::error::{Error, Result};
use crate::specs::Specs;

/// A server version: major, minor, patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Version {
            major,
            minor,
            patch,
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A detected server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detected<'a> {
    /// Engine id in the bundle (`mysql`, `mariadb`, ...).
    pub engine: &'a str,
    pub version: Version,
}

/// A query the caller has to answer for detection. `Handshake` is the version text the server sent when
/// the connection was opened (`mysql_get_server_info`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DetectionQuery<'a> {
    Sql(&'a str),
    Handshake,
}

impl<'a> DetectionQuery<'a> {
    fn of(query: Option<&'a str>) -> Self {
        query.map_or(DetectionQuery::Handshake, DetectionQuery::Sql)
    }

    /// The SQL text, or `None` for the handshake.
    pub fn sql(self) -> Option<&'a str> {
        match self {
            DetectionQuery::Sql(sql) => Some(sql),
            DetectionQuery::Handshake => None,
        }
    }
}

impl Specs {
    /// The engines tried for a protocol, in order.
    fn detection_engines(&self, protocol: &str) -> Result<Vec<&str>> {
        let entry = self
            .protocols
            .get(protocol)
            .ok_or_else(|| Error::NotFound(format!("protocol {protocol:?}")))?;
        Ok(match &entry.detection_order {
            Some(order) => order.iter().map(String::as_str).collect(),
            // database-specs requires detection_order where several engines share a protocol; without
            // one the protocol has one engine (or none), so the order does not matter.
            None => self
                .engines
                .iter()
                .filter(|(_, engine)| engine.protocols.iter().any(|p| p == protocol))
                .map(|(id, _)| id.as_str())
                .collect(),
        })
    }

    /// The distinct queries detection on `protocol` needs, in the order the algorithm consults them.
    pub fn detection_queries(&self, protocol: &str) -> Result<Vec<DetectionQuery<'_>>> {
        let mut queries = Vec::new();
        for id in self.detection_engines(protocol)? {
            let query = DetectionQuery::of(self.engines[id].version_query.as_deref());
            if !queries.contains(&query) {
                queries.push(query);
            }
        }
        Ok(queries)
    }

    /// Detects engine and version. `answer` gets each query of [`Self::detection_queries`] at most once and
    /// returns the text of the first column of the first row (for `Handshake`: the handshake's version
    /// text), or `None` if the query failed. `Ok(None)`: no engine of the protocol matched.
    pub fn detect<'s>(
        &'s self,
        protocol: &str,
        mut answer: impl FnMut(DetectionQuery<'s>) -> Option<String>,
    ) -> Result<Option<Detected<'s>>> {
        let mut answers: Vec<(DetectionQuery<'s>, Option<String>)> = Vec::new();
        for id in self.detection_engines(protocol)? {
            let engine = &self.engines[id];
            let query = DetectionQuery::of(engine.version_query.as_deref());
            let index = match answers.iter().position(|(q, _)| *q == query) {
                Some(index) => index,
                None => {
                    answers.push((query, answer(query)));
                    answers.len() - 1
                }
            };
            let (Some(text), Some(pattern)) = (&answers[index].1, &engine.version_pattern) else {
                continue;
            };
            if let Some(version) = match_version(pattern, text) {
                return Ok(Some(Detected {
                    engine: id,
                    version,
                }));
            }
        }
        Ok(None)
    }
}

/// Applies a `version_pattern` (unanchored search, like database-specs' Python tooling).
fn match_version(pattern: &regex::Regex, text: &str) -> Option<Version> {
    let captures = pattern.captures(text)?;
    let part = |i: usize| -> Option<u32> {
        match captures.get(i) {
            Some(m) => m.as_str().parse().ok(),
            None => Some(0),
        }
    };
    Some(Version::new(part(1)?, part(2)?, part(3)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Two engines on one protocol like MariaDB and MySQL, one that only has the handshake like Sphinx,
    /// and an engine alone on its protocol with an optional patch group like PostgreSQL.
    const BUNDLE: &str = r#"{
        "format_version": 2,
        "engines": {
            "derived": {"protocols": [{"id": "wire"}], "identification": {
                "version_query": "SELECT VERSION()", "version_pattern": "^([0-9]+)\\.([0-9]+)\\.([0-9]+)-Derived"}},
            "hs": {"protocols": [{"id": "wire"}], "identification": {
                "version_pattern": "^([0-9]+)\\.([0-9]+)\\.([0-9]+) \\("}},
            "base": {"protocols": [{"id": "wire"}], "identification": {
                "version_query": "SELECT VERSION()", "version_pattern": "^([0-9]+)\\.([0-9]+)\\.([0-9]+)"}},
            "solo": {"protocols": [{"id": "own"}], "identification": {
                "version_query": "SHOW v", "version_pattern": "^([0-9]+)\\.([0-9]+)(?:\\.([0-9]+))?"}}
        },
        "protocols": {
            "wire": {"detection_order": ["derived", "hs", "base"]},
            "own": {},
            "empty": {}
        }
    }"#;

    fn specs() -> Specs {
        Specs::from_bytes(BUNDLE.as_bytes()).unwrap()
    }

    fn run(
        specs: &Specs,
        protocol: &str,
        answers: &[(DetectionQuery<'_>, Option<&str>)],
    ) -> (Option<(String, String)>, Vec<String>) {
        let map: HashMap<_, _> = answers.iter().cloned().collect();
        let mut asked = Vec::new();
        let found = specs
            .detect(protocol, |q| {
                asked.push(format!("{q:?}"));
                map.get(&q).copied().flatten().map(str::to_owned)
            })
            .unwrap()
            .map(|d| (d.engine.to_owned(), d.version.to_string()));
        (found, asked)
    }

    const VERSION_QUERY: DetectionQuery<'static> = DetectionQuery::Sql("SELECT VERSION()");

    #[test]
    fn queries_are_distinct_and_in_order() {
        let specs = specs();
        assert_eq!(
            specs.detection_queries("wire").unwrap(),
            [VERSION_QUERY, DetectionQuery::Handshake]
        );
        assert_eq!(
            specs.detection_queries("own").unwrap(),
            [DetectionQuery::Sql("SHOW v")]
        );
        assert!(specs.detection_queries("empty").unwrap().is_empty());
        assert!(matches!(
            specs.detection_queries("nope"),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn first_matching_engine_wins() {
        let specs = specs();
        let (found, asked) = run(
            &specs,
            "wire",
            &[(VERSION_QUERY, Some("10.11.6-Derived-log"))],
        );
        assert_eq!(found, Some(("derived".into(), "10.11.6".into())));
        assert_eq!(
            asked,
            ["Sql(\"SELECT VERSION()\")"],
            "stops at the first match"
        );
    }

    #[test]
    fn each_query_is_asked_once() {
        let specs = specs();
        let answers = [
            (VERSION_QUERY, Some("8.4.3")),
            (DetectionQuery::Handshake, Some("8.4.3")),
        ];
        let (found, asked) = run(&specs, "wire", &answers);
        assert_eq!(found, Some(("base".into(), "8.4.3".into())));
        assert_eq!(asked, ["Sql(\"SELECT VERSION()\")", "Handshake"]);
    }

    #[test]
    fn failed_query_falls_through_to_handshake() {
        let specs = specs();
        let answers = [
            (VERSION_QUERY, None),
            (DetectionQuery::Handshake, Some("2.2.11 (95ae9a6)")),
        ];
        let (found, _) = run(&specs, "wire", &answers);
        assert_eq!(found, Some(("hs".into(), "2.2.11".into())));
    }

    #[test]
    fn missing_group_counts_as_zero() {
        let specs = specs();
        let (found, _) = run(
            &specs,
            "own",
            &[(DetectionQuery::Sql("SHOW v"), Some("16.4 (Debian)"))],
        );
        assert_eq!(found, Some(("solo".into(), "16.4.0".into())));
        let (found, _) = run(
            &specs,
            "own",
            &[(DetectionQuery::Sql("SHOW v"), Some("9.6.24"))],
        );
        assert_eq!(found, Some(("solo".into(), "9.6.24".into())));
    }

    #[test]
    fn nothing_matches() {
        let specs = specs();
        let (found, _) = run(
            &specs,
            "wire",
            &[
                (VERSION_QUERY, Some("unknown")),
                (DetectionQuery::Handshake, None),
            ],
        );
        assert_eq!(found, None);
        let (found, asked) = run(&specs, "empty", &[]);
        assert_eq!((found, asked.len()), (None, 0));
    }

    #[test]
    fn unknown_protocol_is_not_found() {
        let specs = specs();
        assert!(matches!(
            specs.detect("nope", |_| None),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn oversized_number_does_not_match() {
        let specs = specs();
        let (found, _) = run(
            &specs,
            "wire",
            &[
                (VERSION_QUERY, Some("99999999999.0.0")),
                (DetectionQuery::Handshake, None),
            ],
        );
        assert_eq!(found, None);
    }
}
