//! The loaded bundle (`dist/db-specs.json` of database-specs).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::catalog::{FunctionList, FunctionListDoc, TypeList, TypeListDoc};
use crate::completion::CompletionRules;
use crate::error::{Error, Result};
use crate::highlight::{ContextDoc, HighlightRules, SyntaxDoc, grammar_keywords};
use crate::lexical::{Lexical, LexicalDoc};
use crate::operation::{Operation, OperationDoc};
use crate::profile::Support;
use crate::query::{Query, QueryDoc};
use crate::server_error::{ErrorCodes, ErrorCodesDoc, ErrorRules, ErrorsDoc};
use crate::statement::{StatementRules, StatementsDoc};
use crate::version::{Range, Version, parse_components};

/// `format_version`s of the bundle this library implements (database-specs `BUNDLE-FORMAT.md`).
///
/// Not 4: its error lists have another layout than the one read here (changed in 5; 3 has none).
pub const SUPPORTED_FORMAT_VERSIONS: &[u64] = &[3, 5, 6, 7, 8, 9, 10, 11, 12];

/// The loaded bundle. Immutable after loading; `Send + Sync`, so one instance can serve every thread.
#[derive(Debug)]
pub struct Specs {
    format_version: u64,
    pub(crate) engines: BTreeMap<String, Engine>,
    pub(crate) protocols: BTreeMap<String, Protocol>,
    pub(crate) capabilities: BTreeMap<String, Capability>,
    /// Lexical specs by id.
    pub(crate) lexicals: BTreeMap<String, Lexical>,
    /// Keyword lists per engine, sorted by version.
    pub(crate) keywords: BTreeMap<String, Vec<KeywordList>>,
    /// Query contracts by id.
    pub(crate) queries: BTreeMap<String, Query>,
    pub(crate) operations: BTreeMap<String, Operation>,
    /// Highlighting context rules by dialect (lexical id).
    pub(crate) contexts: BTreeMap<String, HighlightRules>,
    /// Completion rules by dialect.
    pub(crate) completions: BTreeMap<String, CompletionRules>,
    pub(crate) type_lists: BTreeMap<String, TypeList>,
    pub(crate) function_lists: BTreeMap<String, FunctionList>,
    /// Keywords of each engine's grammars (`syntax`), for the context rules.
    pub(crate) grammar_keywords: BTreeMap<String, HashSet<String>>,
    pub(crate) errors: BTreeMap<String, ErrorRules>,
    pub(crate) error_codes: BTreeMap<String, ErrorCodes>,
    pub(crate) statements: BTreeMap<String, StatementRules>,
}

/// What the library keeps of an engine.
#[derive(Debug)]
pub(crate) struct Engine {
    pub(crate) name: String,
    /// Id of the engine's lexical spec.
    pub(crate) lexical: Option<String>,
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

/// What the library keeps of a capability.
#[derive(Debug)]
pub(crate) struct Capability {
    pub(crate) title: String,
    /// `support` per engine: versioned statements, the last one whose range contains a version wins.
    pub(crate) support: BTreeMap<String, Vec<SupportEntry>>,
}

#[derive(Debug)]
pub(crate) struct SupportEntry {
    pub(crate) range: Range,
    pub(crate) status: Support,
    pub(crate) notes: Vec<String>,
}

/// A generated keyword list (`keywords.<engine>.<version>`) of one tested server version.
#[derive(Debug)]
pub(crate) struct KeywordList {
    /// The version as the bundle writes it (`8.0.46`, `17.12`).
    pub(crate) text: String,
    /// Its components, as written (1 to 3 of them).
    pub(crate) parts: Vec<u32>,
    pub(crate) version: Version,
    pub(crate) method: String,
    pub(crate) complete: bool,
    pub(crate) notes: Vec<String>,
    pub(crate) reserved: Vec<String>,
    pub(crate) nonreserved: Vec<String>,
    pub(crate) reserved_set: HashSet<String>,
    pub(crate) nonreserved_set: HashSet<String>,
}

// The parts of the bundle this version of the library reads. Unknown fields and sections are ignored.

/// The first pass: only `format_version`, any JSON value (a non-number is an unsupported format, not a parse error).
#[derive(Deserialize)]
struct FormatProbe {
    format_version: Option<Value>,
}

#[derive(Deserialize)]
struct BundleDoc {
    engines: BTreeMap<String, EngineDoc>,
    #[serde(default)]
    protocols: BTreeMap<String, ProtocolDoc>,
    #[serde(default)]
    capabilities: BTreeMap<String, CapabilityDoc>,
    #[serde(default)]
    keywords: BTreeMap<String, BTreeMap<String, KeywordsDoc>>,
    #[serde(default)]
    lexical: BTreeMap<String, LexicalDoc>,
    #[serde(default)]
    queries: BTreeMap<String, QueryDoc>,
    #[serde(default)]
    operations: BTreeMap<String, OperationDoc>,
    #[serde(default)]
    context: BTreeMap<String, ContextDoc>,
    #[serde(default)]
    types: BTreeMap<String, TypeListDoc>,
    #[serde(default)]
    functions: BTreeMap<String, FunctionListDoc>,
    #[serde(default)]
    syntax: BTreeMap<String, SyntaxDoc>,
    #[serde(default)]
    errors: BTreeMap<String, ErrorsDoc>,
    #[serde(default)]
    error_codes: BTreeMap<String, ErrorCodesDoc>,
    #[serde(default)]
    statements: BTreeMap<String, StatementsDoc>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct EngineDoc {
    name: String,
    lexical: Option<String>,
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

#[derive(Deserialize, Default)]
#[serde(default)]
struct CapabilityDoc {
    title: String,
    support: BTreeMap<String, Vec<SupportDoc>>,
}

#[derive(Deserialize)]
struct SupportDoc {
    since: Option<String>,
    until: Option<String>,
    status: Support,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct KeywordsDoc {
    #[serde(default)]
    method: String,
    #[serde(default)]
    complete: bool,
    #[serde(default)]
    notes: Vec<String>,
    reserved: Vec<String>,
    #[serde(default)]
    nonreserved: Vec<String>,
}

impl Specs {
    /// Loads a bundle from a file.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Loads a bundle from its JSON bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        // Check the format before the structure: a newer format may have changed the structure. Both passes read
        // the bytes directly and skip what they do not need (sections this library does not read, such as
        // `verification` or `syntax`), so no JSON tree of the whole bundle is ever built.
        let probe: FormatProbe =
            serde_json::from_slice(bytes).map_err(|e| Error::Parse(e.to_string()))?;
        let format_version = probe.format_version.as_ref().and_then(Value::as_u64);
        let format_version = match format_version {
            Some(v) if SUPPORTED_FORMAT_VERSIONS.contains(&v) => v,
            found => return Err(Error::UnsupportedFormat { found }),
        };
        let doc: BundleDoc =
            serde_json::from_slice(bytes).map_err(|e| Error::Parse(e.to_string()))?;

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
                    name: engine.name,
                    lexical: engine.lexical,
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
        let mut lexicals = BTreeMap::new();
        for (id, lexical) in doc.lexical {
            lexicals.insert(id.clone(), Lexical::from_doc(&id, lexical)?);
        }
        for (id, engine) in &engines {
            if let Some(lexical) = &engine.lexical
                && !lexicals.contains_key(lexical)
            {
                return Err(Error::Parse(format!(
                    "engines.{id}.lexical: unknown lexical spec {lexical:?}"
                )));
            }
        }
        let mut capabilities = BTreeMap::new();
        for (id, capability) in doc.capabilities {
            let mut support = BTreeMap::new();
            for (engine, entries) in capability.support {
                let entries = entries
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let field = format!("capabilities.{id}.support.{engine}[{i}]");
                        Ok(SupportEntry {
                            range: Range::parse(e.since.as_deref(), e.until.as_deref(), &field)?,
                            status: e.status,
                            notes: e.notes,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                support.insert(engine, entries);
            }
            capabilities.insert(
                id,
                Capability {
                    title: capability.title,
                    support,
                },
            );
        }
        let mut keywords = BTreeMap::new();
        for (engine, lists) in doc.keywords {
            let mut lists = lists
                .into_iter()
                .map(|(text, list)| {
                    let parts = parse_components(&text, &format!("keywords.{engine}"))?;
                    let part = |i: usize| parts.get(i).copied().unwrap_or(0);
                    Ok(KeywordList {
                        version: Version::new(part(0), part(1), part(2)),
                        parts,
                        text,
                        method: list.method,
                        complete: list.complete,
                        notes: list.notes,
                        reserved_set: list.reserved.iter().cloned().collect(),
                        nonreserved_set: list.nonreserved.iter().cloned().collect(),
                        reserved: list.reserved,
                        nonreserved: list.nonreserved,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            lists.sort_by_key(|l| l.version);
            keywords.insert(engine, lists);
        }
        let queries = doc
            .queries
            .into_iter()
            .map(|(id, q)| Ok((id.clone(), Query::from_doc(&id, q)?)))
            .collect::<Result<_>>()?;
        let operations = doc
            .operations
            .into_iter()
            .map(|(id, o)| Ok((id.clone(), Operation::from_doc(&id, o)?)))
            .collect::<Result<_>>()?;
        let mut contexts = BTreeMap::new();
        let mut completions = BTreeMap::new();
        for (id, mut c) in doc.context {
            let rules = HighlightRules::from_doc(&id, &c)?;
            if let Some(completion) = c.completion.take() {
                completions.insert(
                    id.clone(),
                    CompletionRules::from_doc(
                        &id,
                        completion,
                        rules.qualifier.as_deref(),
                        &rules.name_skip,
                    )?,
                );
            }
            contexts.insert(id, rules);
        }
        let type_lists = doc
            .types
            .into_iter()
            .map(|(id, t)| Ok((id.clone(), TypeList::from_doc(&id, t)?)))
            .collect::<Result<_>>()?;
        let function_lists = doc
            .functions
            .into_iter()
            .map(|(id, f)| Ok((id.clone(), FunctionList::from_doc(&id, f)?)))
            .collect::<Result<_>>()?;
        let errors = doc
            .errors
            .into_iter()
            .map(|(id, e)| Ok((id.clone(), ErrorRules::from_doc(&id, e)?)))
            .collect::<Result<_>>()?;
        let error_codes = doc
            .error_codes
            .into_iter()
            .map(|(id, e)| Ok((id.clone(), ErrorCodes::from_doc(&id, e)?)))
            .collect::<Result<_>>()?;
        let statements = doc
            .statements
            .into_iter()
            .map(|(id, s)| Ok((id.clone(), StatementRules::from_doc(&id, s)?)))
            .collect::<Result<_>>()?;
        Ok(Specs {
            format_version,
            errors,
            error_codes,
            statements,
            contexts,
            completions,
            type_lists,
            function_lists,
            grammar_keywords: grammar_keywords(doc.syntax),
            engines,
            protocols,
            capabilities,
            lexicals,
            keywords,
            queries,
            operations,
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

    /// Ids of all capabilities in the bundle, sorted.
    pub fn capability_ids(&self) -> Vec<&str> {
        self.capabilities.keys().map(String::as_str).collect()
    }

    /// Ids of all query contracts in the bundle, sorted.
    pub fn query_ids(&self) -> Vec<&str> {
        self.queries.keys().map(String::as_str).collect()
    }

    /// Ids of all operations in the bundle, sorted.
    pub fn operation_ids(&self) -> Vec<&str> {
        self.operations.keys().map(String::as_str).collect()
    }

    /// Ids of all wire protocols in the bundle, sorted.
    pub fn protocol_ids(&self) -> Vec<&str> {
        self.protocols.keys().map(String::as_str).collect()
    }

    /// An engine's display name (`MySQL`, ...), `None` for an id that is not in the bundle.
    pub fn engine_name(&self, id: &str) -> Option<&str> {
        self.engines.get(id).map(|e| e.name.as_str())
    }

    /// A capability's title, `None` for an id that is not in the bundle.
    pub fn capability_title(&self, id: &str) -> Option<&str> {
        self.capabilities.get(id).map(|c| c.title.as_str())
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
            Specs::from_bytes(br#"{"format_version": 3, "engines": {"b": {}, "a": {}}}"#).unwrap();
        assert_eq!(specs.format_version(), 3);
        assert_eq!(specs.engine_ids(), ["a", "b"]);
        assert!(specs.protocol_ids().is_empty());
    }

    #[test]
    fn ignores_unknown_sections_and_fields() {
        let specs = Specs::from_bytes(
            br#"{"format_version": 3, "later": [1, 2],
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
        let err = Specs::from_bytes(br#"{"format_version": 2, "engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: Some(2) }));
        let err = Specs::from_bytes(br#"{"format_version": 99, "engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: Some(99) }));
    }

    #[test]
    fn rejects_missing_format_version() {
        let err = Specs::from_bytes(br#"{"engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: None }));
    }

    #[test]
    fn checks_the_format_before_the_structure() {
        // A newer format with a structure this library cannot read is an unsupported format, not a parse error.
        let err = Specs::from_bytes(br#"{"engines": [1, 2], "format_version": 99}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: Some(99) }));
        let err = Specs::from_bytes(br#"{"format_version": "3", "engines": {}}"#).unwrap_err();
        assert!(matches!(err, Error::UnsupportedFormat { found: None }));
    }

    #[test]
    fn skips_sections_it_does_not_read() {
        // Large or deeply nested unknown sections are skipped, whatever their shape.
        let bundle = br#"{"verification": {"a": [[[{"b": null}]]], "c": "x"}, "later-section": [1, "two", {}],
            "format_version": 3, "engines": {"e": {"name": "E"}}, "another": {"f": {"forms": []}}}"#;
        let specs = Specs::from_bytes(bundle).unwrap();
        assert_eq!(specs.engine_ids(), ["e"]);
    }

    #[test]
    fn rejects_invalid_json_and_structure() {
        assert!(matches!(Specs::from_bytes(b"{"), Err(Error::Parse(_))));
        assert!(matches!(
            Specs::from_bytes(br#"{"format_version": 3}"#),
            Err(Error::Parse(_))
        ));
    }

    #[test]
    fn rejects_bad_version_patterns() {
        for pattern in [r#"([0-9]+"#, r#"^([0-9]+)\\.([0-9]+)"#] {
            let json = format!(
                r#"{{"format_version": 3, "engines": {{"e": {{"identification": {{"version_pattern": "{pattern}"}}}}}}}}"#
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
            br#"{"format_version": 3, "engines": {"a": {}},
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
