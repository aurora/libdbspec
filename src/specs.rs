//! The loaded bundle (`dist/db-specs.json` of database-specs).

use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{Error, Result};

/// `format_version`s of the bundle this library implements (database-specs `BUNDLE-FORMAT.md`).
pub const SUPPORTED_FORMAT_VERSIONS: &[u64] = &[2];

/// The loaded bundle. Immutable after loading; `Send + Sync`, so one instance can serve every thread.
#[derive(Debug)]
pub struct Specs {
    format_version: u64,
    pub(crate) engines: BTreeMap<String, Engine>,
    pub(crate) protocols: BTreeMap<String, Protocol>,
}

/// What the library keeps of an engine.
#[derive(Debug)]
pub(crate) struct Engine {
    /// Ids of the wire protocols the engine speaks.
    pub(crate) protocols: Vec<String>,
    /// `identification.version_query`; `None` means the handshake's version text.
    pub(crate) version_query: Option<String>,
    /// `identification.version_pattern`, compiled; groups 1-3 are major, minor, patch.
    pub(crate) version_pattern: Option<Regex>,
}

/// What the library keeps of a wire protocol.
#[derive(Debug)]
pub(crate) struct Protocol {
    pub(crate) detection_order: Option<Vec<String>>,
}

// The parts of the bundle this version of the library reads. Unknown fields and sections are ignored.

#[derive(Deserialize)]
struct BundleDoc {
    engines: BTreeMap<String, EngineDoc>,
    #[serde(default)]
    protocols: BTreeMap<String, ProtocolDoc>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct EngineDoc {
    protocols: Vec<ProfileDoc>,
    identification: IdentificationDoc,
}

#[derive(Deserialize)]
struct ProfileDoc {
    id: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IdentificationDoc {
    version_query: Option<String>,
    version_pattern: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProtocolDoc {
    detection_order: Option<Vec<String>>,
}

impl Specs {
    /// Loads a bundle from a file.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Loads a bundle from its JSON bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let root: Value = serde_json::from_slice(bytes).map_err(|e| Error::Parse(e.to_string()))?;
        // Check the format before the structure: a newer format may have changed the structure.
        let format_version = root.get("format_version").and_then(Value::as_u64);
        let format_version = match format_version {
            Some(v) if SUPPORTED_FORMAT_VERSIONS.contains(&v) => v,
            found => return Err(Error::UnsupportedFormat { found }),
        };
        let doc: BundleDoc =
            serde_json::from_value(root).map_err(|e| Error::Parse(e.to_string()))?;

        let mut engines = BTreeMap::new();
        for (id, engine) in doc.engines {
            let version_pattern = engine
                .identification
                .version_pattern
                .as_deref()
                .map(|pattern| compile_version_pattern(&id, pattern))
                .transpose()?;
            engines.insert(
                id,
                Engine {
                    protocols: engine.protocols.into_iter().map(|p| p.id).collect(),
                    version_query: engine.identification.version_query,
                    version_pattern,
                },
            );
        }
        let mut protocols = BTreeMap::new();
        for (id, protocol) in doc.protocols {
            for engine in protocol.detection_order.iter().flatten() {
                if !engines.contains_key(engine) {
                    return Err(Error::Parse(format!(
                        "protocols.{id}.detection_order: unknown engine {engine:?}"
                    )));
                }
            }
            protocols.insert(
                id,
                Protocol {
                    detection_order: protocol.detection_order,
                },
            );
        }
        Ok(Specs {
            format_version,
            engines,
            protocols,
        })
    }

    /// The bundle's `format_version`.
    pub fn format_version(&self) -> u64 {
        self.format_version
    }

    /// Ids of all engines in the bundle, sorted.
    pub fn engine_ids(&self) -> Vec<&str> {
        self.engines.keys().map(String::as_str).collect()
    }

    /// Ids of all wire protocols in the bundle, sorted.
    pub fn protocol_ids(&self) -> Vec<&str> {
        self.protocols.keys().map(String::as_str).collect()
    }
}

/// Compiles a `version_pattern`; database-specs defines exactly three groups (major, minor, patch).
fn compile_version_pattern(engine: &str, pattern: &str) -> Result<Regex> {
    let regex = Regex::new(pattern).map_err(|e| {
        Error::Parse(format!(
            "engines.{engine}.identification.version_pattern: {e}"
        ))
    })?;
    if regex.captures_len() != 4 {
        return Err(Error::Parse(format!(
            "engines.{engine}.identification.version_pattern: {} capture groups, expected 3",
            regex.captures_len() - 1
        )));
    }
    Ok(regex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_minimal_bundle() {
        let specs =
            Specs::from_bytes(br#"{"format_version": 2, "engines": {"b": {}, "a": {}}}"#).unwrap();
        assert_eq!(specs.format_version(), 2);
        assert_eq!(specs.engine_ids(), ["a", "b"]);
        assert!(specs.protocol_ids().is_empty());
    }

    #[test]
    fn ignores_unknown_sections_and_fields() {
        let specs = Specs::from_bytes(
            br#"{"format_version": 2, "later": [1, 2],
                 "engines": {"e": {"name": "E", "protocols": [{"id": "p", "default_port": 1}],
                                   "identification": {"notes": ["x"]}}},
                 "protocols": {"p": {"name": "P", "types": {}}}}"#,
        )
        .unwrap();
        assert_eq!(specs.engine_ids(), ["e"]);
        assert_eq!(specs.engines["e"].protocols, ["p"]);
        assert_eq!(specs.protocol_ids(), ["p"]);
    }

    #[test]
    fn rejects_unknown_format_version() {
        let err = Specs::from_bytes(br#"{"format_version": 1, "engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: Some(1) }));
        let err = Specs::from_bytes(br#"{"format_version": 3, "engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: Some(3) }));
    }

    #[test]
    fn rejects_missing_format_version() {
        let err = Specs::from_bytes(br#"{"engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: None }));
    }

    #[test]
    fn rejects_invalid_json_and_structure() {
        assert!(matches!(Specs::from_bytes(b"{"), Err(Error::Parse(_))));
        assert!(matches!(
            Specs::from_bytes(br#"{"format_version": 2}"#),
            Err(Error::Parse(_))
        ));
    }

    #[test]
    fn rejects_bad_version_patterns() {
        for pattern in [r#"([0-9]+"#, r#"^([0-9]+)\\.([0-9]+)"#] {
            let json = format!(
                r#"{{"format_version": 2, "engines": {{"e": {{"identification": {{"version_pattern": "{pattern}"}}}}}}}}"#
            );
            let err = Specs::from_bytes(json.as_bytes()).unwrap_err();
            assert!(
                matches!(err, Error::Parse(ref m) if m.contains("engines.e.")),
                "{err}"
            );
        }
    }

    #[test]
    fn rejects_unknown_engine_in_detection_order() {
        let err = Specs::from_bytes(
            br#"{"format_version": 2, "engines": {"a": {}},
                 "protocols": {"p": {"detection_order": ["a", "b"]}}}"#,
        )
        .unwrap_err();
        assert!(
            matches!(err, Error::Parse(ref m) if m.contains("\"b\"")),
            "{err}"
        );
    }

    #[test]
    fn is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Specs>();
    }
}
