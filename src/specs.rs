//! The loaded bundle (`dist/db-specs.json` of database-specs).

use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::error::{Error, Result};

/// `format_version`s of the bundle this library implements (database-specs `BUNDLE-FORMAT.md`).
pub const SUPPORTED_FORMAT_VERSIONS: &[u64] = &[2];

/// The loaded bundle. Immutable after loading; `Send + Sync`, so one instance can serve every thread.
#[derive(Debug)]
pub struct Specs {
    format_version: u64,
    engines: Map<String, Value>,
}

/// The parts of the bundle this version of the library reads. Other sections are ignored.
#[derive(Deserialize)]
struct Bundle {
    engines: Map<String, Value>,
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
        match format_version {
            Some(v) if SUPPORTED_FORMAT_VERSIONS.contains(&v) => {}
            found => return Err(Error::UnsupportedFormat { found }),
        }
        let bundle: Bundle =
            serde_json::from_value(root).map_err(|e| Error::Parse(e.to_string()))?;
        Ok(Specs {
            format_version: format_version.unwrap_or_default(),
            engines: bundle.engines,
        })
    }

    /// The bundle's `format_version`.
    pub fn format_version(&self) -> u64 {
        self.format_version
    }

    /// Ids of all engines in the bundle, sorted.
    pub fn engine_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.engines.keys().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }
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
    }

    #[test]
    fn ignores_unknown_sections() {
        let specs =
            Specs::from_bytes(br#"{"format_version": 2, "engines": {}, "later": [1, 2]}"#).unwrap();
        assert!(specs.engine_ids().is_empty());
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
    fn is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Specs>();
    }
}
