//! One server as the specs see it: engine and version, and the answers that depend on them (ADR-0001,
//! decision 4). Rules from database-specs' README, "Conventions": capability ranges (`since` inclusive,
//! `until` exclusive, the last matching entry wins, an engine or version without an entry is `unknown`) and
//! "Keyword lists".

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::completion::CompletionRules;
use crate::error::{Error, Result};
use crate::highlight::{self, ClassifiedToken, HighlightRules};
use crate::lexer::{Lexer, SplitOptions, Token, Unit};
use crate::lexical::Lexical;
use crate::specs::{KeywordList, Specs};
use crate::version::Version;

/// Support of a capability. `Unknown` means not researched, never unsupported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Support {
    Supported,
    Partial,
    Unsupported,
    Unknown,
}

impl Support {
    pub fn as_str(self) -> &'static str {
        match self {
            Support::Supported => "supported",
            Support::Partial => "partial",
            Support::Unsupported => "unsupported",
            Support::Unknown => "unknown",
        }
    }
}

/// A capability for one server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityStatus<'s> {
    pub status: Support,
    /// Notes of the entry that applies (empty for `Unknown`).
    pub notes: &'s [String],
}

/// What a word is for one server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeywordStatus {
    /// Fails as an unquoted name.
    Reserved,
    /// A keyword that may be used as a name.
    Nonreserved,
    /// Not a keyword (the list is complete).
    NotKeyword,
    /// Not reserved; whether it is a keyword is unknown (the list has no complete nonreserved part).
    NotReserved,
    /// No keyword list applies to this version.
    Unknown,
}

/// The keyword list that applies to a server.
#[derive(Clone, Copy, Debug)]
pub struct Keywords<'s> {
    list: &'s KeywordList,
    exact: bool,
}

impl<'s> Keywords<'s> {
    /// The version the list was generated from (`8.0.46`, `17.12`).
    pub fn version(&self) -> &'s str {
        &self.list.text
    }
    /// Whether that version is the server's version.
    pub fn exact(&self) -> bool {
        self.exact
    }
    /// How the list was made (`grammar`, ...).
    pub fn method(&self) -> &'s str {
        &self.list.method
    }
    /// Whether `nonreserved` holds every other keyword.
    pub fn complete(&self) -> bool {
        self.list.complete
    }
    /// The list's notes (how it was made, what it misses).
    pub fn notes(&self) -> &'s [String] {
        &self.list.notes
    }
    pub fn reserved(&self) -> &'s [String] {
        &self.list.reserved
    }
    pub fn nonreserved(&self) -> &'s [String] {
        &self.list.nonreserved
    }
}

/// One server: an engine of the bundle, a version and the session settings the lexical spec refers to
/// (`sql_mode`, `standard_conforming_strings`, `QUOTED_IDENTIFIER`). Borrows the specs.
#[derive(Clone, Debug)]
pub struct Profile<'s> {
    specs: &'s Specs,
    engine: &'s str,
    version: Version,
    settings: BTreeMap<String, String>,
    /// The type and function lists for the version (highlighting), computed on first use; shared by clones.
    catalog: Arc<OnceLock<Catalog>>,
}

impl Specs {
    /// The profile of a server. Fails with `NotFound` for an engine that is not in the bundle.
    pub fn profile(&self, engine: &str, version: Version) -> Result<Profile<'_>> {
        let (engine, _) = self
            .engines
            .get_key_value(engine)
            .ok_or_else(|| Error::NotFound(format!("engine {engine:?}")))?;
        Ok(Profile {
            specs: self,
            engine,
            version,
            settings: BTreeMap::new(),
            catalog: Arc::new(OnceLock::new()),
        })
    }
}

impl<'s> Profile<'s> {
    /// Engine id (`mysql`, ...).
    pub fn engine(&self) -> &'s str {
        self.engine
    }

    pub fn version(&self) -> Version {
        self.version
    }

    /// This profile with a session setting's current value as text (`@@sql_mode`: a comma-separated list).
    pub fn with_setting(mut self, name: &str, value: &str) -> Self {
        self.settings.insert(name.to_owned(), value.to_owned());
        self
    }

    pub fn settings(&self) -> &BTreeMap<String, String> {
        &self.settings
    }

    pub(crate) fn specs(&self) -> &'s Specs {
        self.specs
    }

    pub(crate) fn lexical(&self) -> Result<&'s Lexical> {
        let engine = &self.specs.engines[self.engine];
        engine
            .lexical
            .as_ref()
            .and_then(|id| self.specs.lexicals.get(id))
            .ok_or_else(|| Error::NotFound(format!("lexical spec of engine {:?}", self.engine)))
    }

    /// `name` as a quoted identifier (database-specs README, "Queries and templates"). Fails with
    /// `InvalidValue` where the dialect cannot write it (the closing quote without an escape).
    pub fn quote_identifier(&self, name: &str) -> Result<String> {
        self.lexical()?
            .quote_identifier(name, self.version, &self.settings)
    }

    /// `value` as a string literal, with the escapes of the session settings (`NO_BACKSLASH_ESCAPES`,
    /// `standard_conforming_strings`). Fails with `InvalidValue` where the dialect cannot write it.
    pub fn quote_string(&self, value: &str) -> Result<String> {
        self.lexical()?
            .quote_string(value, self.version, &self.settings)
    }

    pub(crate) fn lexer(&self) -> Result<Lexer<'_>> {
        Ok(Lexer::new(self.lexical()?, self.version, &self.settings))
    }

    /// The tokens of `sql` (database-specs README, "Lexing and splitting"). Fails with `NotFound` when the
    /// engine has no lexical spec.
    pub fn tokens(&self, sql: &str) -> Result<Vec<Token<'_>>> {
        Ok(self.lexer()?.tokens(sql, None))
    }

    /// The statements (or batches) of a script a client sends, in order.
    pub fn split(&self, sql: &str) -> Result<Vec<Unit>> {
        self.split_from(sql, None)
    }

    /// `split` with the terminator in effect at the start of `sql` (a unit's `terminator`, ADR-0005); `None` or
    /// empty: the dialect's.
    pub fn split_from(&self, sql: &str, terminator: Option<&str>) -> Result<Vec<Unit>> {
        self.split_with(
            sql,
            SplitOptions {
                terminator,
                ..SplitOptions::default()
            },
        )
    }

    /// `split` with options (database-specs README, "Splitting").
    pub fn split_with(&self, sql: &str, options: SplitOptions<'_>) -> Result<Vec<Unit>> {
        Ok(self.lexer()?.split(sql, options))
    }

    /// The tokens as JSON, like `dbspecs show tokens --json` (its `tokens` array): `[{"kind", "start", "end",
    /// "text", "sub"?, "version"?, "terminator"?, "count"?, "unterminated"?}]`.
    pub fn tokens_json(&self, sql: &str) -> Result<String> {
        let tokens: Vec<Value> = self
            .tokens(sql)?
            .iter()
            .map(|t| token_json(sql, t))
            .collect();
        Ok(Value::Array(tokens).to_string())
    }

    /// The units as JSON, like `dbspecs show split --json` (its `units` array): `[{"kind", "start", "end",
    /// "text", "repeat"?, "complete"?: false, "changes_setting"?: [setting]}]`.
    pub fn split_json(&self, sql: &str) -> Result<String> {
        self.split_json_with(sql, SplitOptions::default())
    }

    /// `split_json` with options.
    pub fn split_json_with(&self, sql: &str, options: SplitOptions<'_>) -> Result<String> {
        let units: Vec<Value> = self
            .split_with(sql, options)?
            .iter()
            .map(|u| unit_json(sql, u))
            .collect();
        Ok(Value::Array(units).to_string())
    }

    /// Every token but whitespace with its class for highlighting (database-specs' README, "Highlighting"), the
    /// context rules applied. Fails with `NotFound` when the engine has no lexical spec.
    pub fn highlight(&self, sql: &str) -> Result<Vec<ClassifiedToken>> {
        self.highlight_from(sql, None)
    }

    /// `highlight` with the terminator in effect at the start of `sql` (a unit's `terminator`, ADR-0005).
    pub fn highlight_from(
        &self,
        sql: &str,
        terminator: Option<&str>,
    ) -> Result<Vec<ClassifiedToken>> {
        let tokens = self.lexer()?.tokens(sql, terminator);
        Ok(highlight::classify(self, sql, &tokens))
    }

    /// This profile sharing `catalog` (the C ABI keeps one per handle).
    pub(crate) fn with_catalog(mut self, catalog: Arc<OnceLock<Catalog>>) -> Self {
        self.catalog = catalog;
        self
    }

    /// The classified tokens as JSON, like `dbspecs show highlight --json` (its `tokens`): `[{"class", "start",
    /// "end", "text"}]`.
    pub fn highlight_json(&self, sql: &str) -> Result<String> {
        Ok(highlight::to_json(sql, &self.highlight(sql)?))
    }

    /// The context rules of the engine's dialect, if it has any.
    pub(crate) fn highlight_rules(&self) -> Option<&'s HighlightRules> {
        let lexical = self.specs.engines[self.engine].lexical.as_ref()?;
        self.specs.contexts.get(lexical)
    }

    /// The completion rules of the engine's dialect, if it has any.
    pub(crate) fn completion_rules(&self) -> Option<&'s CompletionRules> {
        let lexical = self.specs.engines[self.engine].lexical.as_ref()?;
        self.specs.completions.get(lexical)
    }

    pub(crate) fn catalog(&self) -> &Catalog {
        self.catalog.get_or_init(|| {
            Catalog::new(
                self.specs.type_lists.get(self.engine),
                self.specs.function_lists.get(self.engine),
                self.version,
            )
        })
    }

    /// The keywords of the engine's grammars.
    pub(crate) fn grammar_keywords(&self) -> Option<&'s HashSet<String>> {
        self.specs.grammar_keywords.get(self.engine)
    }

    /// The engine's display name (`MySQL`, ...).
    pub fn name(&self) -> &'s str {
        &self.specs.engines[self.engine].name
    }

    /// A capability (`dml.returning`, ...) for this server. Fails with `NotFound` for an id that is not in
    /// the bundle.
    pub fn capability(&self, id: &str) -> Result<CapabilityStatus<'s>> {
        let capability = self
            .specs
            .capabilities
            .get(id)
            .ok_or_else(|| Error::NotFound(format!("capability {id:?}")))?;
        let entry = capability.support.get(self.engine).and_then(|entries| {
            entries
                .iter()
                .rev()
                .find(|e| e.range.contains(self.version))
        });
        Ok(match entry {
            Some(e) => CapabilityStatus {
                status: e.status,
                notes: &e.notes,
            },
            None => CapabilityStatus {
                status: Support::Unknown,
                notes: &[],
            },
        })
    }

    /// The keyword list that applies (README, "Keyword lists"): the same version; else the closest list of
    /// the same series (the older one on a tie); else the newest list of an older series; else none.
    pub fn keywords(&self) -> Option<Keywords<'s>> {
        let lists = self.specs.keywords.get(self.engine)?;
        if let Some(list) = lists.iter().find(|l| l.version == self.version) {
            return Some(Keywords { list, exact: true });
        }
        let want = self.version.parts();
        // A list's series is its version without the last component (all of it if it has only one).
        let series = |l: &KeywordList| -> usize { l.parts.len().saturating_sub(1).max(1) };
        let want_series = |l: &KeywordList| &want[..series(l)];
        let same = lists
            .iter()
            .filter(|l| l.parts[..series(l)] == *want_series(l))
            .min_by_key(|l| {
                let last = *l.parts.last().expect("a version has components");
                (last.abs_diff(want[series(l)]), l.version)
            });
        let list = same.or_else(|| {
            lists
                .iter()
                .filter(|l| l.parts[..series(l)] < *want_series(l))
                .max_by_key(|l| l.version)
        })?;
        Some(Keywords { list, exact: false })
    }

    /// What `word` is for this server (compared in upper case).
    pub fn keyword(&self, word: &str) -> KeywordStatus {
        let Some(keywords) = self.keywords() else {
            return KeywordStatus::Unknown;
        };
        let word = word.to_uppercase();
        let list = keywords.list;
        if list.reserved_set.contains(&word) {
            KeywordStatus::Reserved
        } else if list.nonreserved_set.contains(&word) {
            KeywordStatus::Nonreserved
        } else if list.complete {
            KeywordStatus::NotKeyword
        } else {
            KeywordStatus::NotReserved
        }
    }

    /// The whole profile as JSON: `{"engine", "name", "version", "capabilities": {id: {"title", "status", "notes"}},
    /// "keywords": {"version", "exact", "method", "complete", "notes", "reserved", "nonreserved"} or null}`.
    pub fn to_json(&self) -> String {
        let mut capabilities = Map::new();
        for (id, capability) in &self.specs.capabilities {
            let c = self.capability(id).expect("id from the bundle");
            capabilities.insert(
                id.clone(),
                json!({"title": capability.title, "status": c.status.as_str(), "notes": c.notes}),
            );
        }
        let keywords = self.keywords().map_or(Value::Null, |k| {
            json!({
                "version": k.version(),
                "exact": k.exact(),
                "method": k.method(),
                "complete": k.complete(),
                "notes": k.list.notes,
                "reserved": k.reserved(),
                "nonreserved": k.nonreserved(),
            })
        });
        json!({
            "engine": self.engine,
            "name": self.name(),
            "version": self.version.to_string(),
            "capabilities": capabilities,
            "keywords": keywords,
        })
        .to_string()
    }
}

pub(crate) fn token_json(sql: &str, t: &Token<'_>) -> Value {
    let mut m = Map::new();
    m.insert("kind".into(), t.kind.as_str().into());
    m.insert("start".into(), t.start.into());
    m.insert("end".into(), t.end.into());
    m.insert("text".into(), sql[t.start..t.end].into());
    if let Some(sub) = t.sub {
        m.insert("sub".into(), sub.into());
    }
    if let Some(v) = t.version {
        m.insert("version".into(), v.to_string().into());
    }
    if let Some(term) = &t.terminator {
        m.insert("terminator".into(), term.as_str().into());
    }
    if let Some(count) = t.count {
        m.insert("count".into(), count.into());
    }
    if t.unterminated {
        m.insert("unterminated".into(), true.into());
    }
    Value::Object(m)
}

pub(crate) fn unit_json(sql: &str, u: &Unit) -> Value {
    let mut m = Map::new();
    m.insert("kind".into(), u.kind.as_str().into());
    m.insert("start".into(), u.start.into());
    m.insert("end".into(), u.end.into());
    m.insert("text".into(), sql[u.start..u.end].into());
    if let Some(repeat) = u.repeat {
        m.insert("repeat".into(), repeat.into());
    }
    if !u.complete {
        m.insert("complete".into(), false.into());
    }
    if !u.changes_setting.is_empty() {
        m.insert("changes_setting".into(), u.changes_setting.clone().into());
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUNDLE: &str = r#"{
        "format_version": 3,
        "engines": {"e": {"name": "Engine"}, "other": {}},
        "capabilities": {
            "dml.returning": {"title": "RETURNING", "support": {"e": [
                {"until": "8.0.16", "status": "unsupported"},
                {"since": "8.0.16", "status": "supported", "notes": ["since 8.0.16"]},
                {"since": "9", "status": "partial"}
            ]}},
            "ddl.other": {"title": "Other", "support": {}}
        },
        "keywords": {"e": {
            "8.0.19": {"method": "grammar", "complete": true, "reserved": ["RANK"], "nonreserved": ["OFF"]},
            "8.0.22": {"method": "grammar", "complete": true, "reserved": ["RANK", "LATERAL"]},
            "8.0.9": {"method": "grammar", "complete": true, "reserved": []},
            "8.0.11": {"method": "grammar", "complete": true, "reserved": []},
            "5.7.44": {"method": "probe", "complete": false, "reserved": []},
            "17.12": {"method": "grammar", "complete": true, "reserved": []}
        }}
    }"#;

    fn specs() -> Specs {
        Specs::from_bytes(BUNDLE.as_bytes()).unwrap()
    }

    fn status(specs: &Specs, v: Version, id: &str) -> Support {
        specs
            .profile("e", v)
            .unwrap()
            .capability(id)
            .unwrap()
            .status
    }

    #[test]
    fn capability_ranges_and_last_match_wins() {
        let specs = specs();
        let id = "dml.returning";
        assert_eq!(
            status(&specs, Version::new(8, 0, 15), id),
            Support::Unsupported
        );
        assert_eq!(
            status(&specs, Version::new(8, 0, 16), id),
            Support::Supported
        );
        assert_eq!(status(&specs, Version::new(9, 1, 0), id), Support::Partial);
        assert_eq!(
            status(&specs, Version::new(8, 0, 16), "ddl.other"),
            Support::Unknown
        );
        let other = specs.profile("other", Version::new(1, 0, 0)).unwrap();
        assert_eq!(other.capability(id).unwrap().status, Support::Unknown);
        let p = specs.profile("e", Version::new(8, 0, 20)).unwrap();
        assert_eq!(p.capability(id).unwrap().notes, ["since 8.0.16"]);
    }

    #[test]
    fn unknown_ids_are_not_found() {
        let specs = specs();
        assert!(matches!(
            specs.profile("nope", Version::new(1, 0, 0)),
            Err(Error::NotFound(_))
        ));
        let p = specs.profile("e", Version::new(1, 0, 0)).unwrap();
        assert!(matches!(p.capability("nope"), Err(Error::NotFound(_))));
    }

    fn list(specs: &Specs, v: Version) -> Option<(String, bool)> {
        let p = specs.profile("e", v).unwrap();
        p.keywords().map(|k| (k.version().to_owned(), k.exact()))
    }

    #[test]
    fn keyword_list_resolution() {
        let specs = specs();
        let l = |s: &str, exact| Some((s.to_owned(), exact));
        assert_eq!(list(&specs, Version::new(8, 0, 19)), l("8.0.19", true));
        assert_eq!(list(&specs, Version::new(17, 12, 0)), l("17.12", true));
        assert_eq!(list(&specs, Version::new(8, 0, 20)), l("8.0.19", false));
        assert_eq!(list(&specs, Version::new(8, 0, 21)), l("8.0.22", false));
        assert_eq!(list(&specs, Version::new(8, 0, 10)), l("8.0.9", false)); // tie: the older one
        assert_eq!(list(&specs, Version::new(8, 1, 0)), l("8.0.22", false)); // newest of an older series
        assert_eq!(list(&specs, Version::new(17, 0, 0)), l("17.12", false));
        assert_eq!(list(&specs, Version::new(5, 6, 0)), None);
    }

    #[test]
    fn keyword_status() {
        let specs = specs();
        let p = specs.profile("e", Version::new(8, 0, 19)).unwrap();
        assert_eq!(p.keyword("rank"), KeywordStatus::Reserved);
        assert_eq!(p.keyword("Off"), KeywordStatus::Nonreserved);
        assert_eq!(p.keyword("lateral"), KeywordStatus::NotKeyword);
        let p = specs.profile("e", Version::new(5, 7, 44)).unwrap();
        assert_eq!(p.keyword("lateral"), KeywordStatus::NotReserved);
        let p = specs.profile("e", Version::new(1, 0, 0)).unwrap();
        assert_eq!(p.keyword("rank"), KeywordStatus::Unknown);
        let p = specs.profile("other", Version::new(8, 0, 19)).unwrap();
        assert_eq!(p.keyword("rank"), KeywordStatus::Unknown);
    }

    #[test]
    fn profile_json() {
        let specs = specs();
        let p = specs.profile("e", Version::new(8, 0, 20)).unwrap();
        let v: Value = serde_json::from_str(&p.to_json()).unwrap();
        assert_eq!(v["engine"], "e");
        assert_eq!(v["name"], "Engine");
        assert_eq!(v["version"], "8.0.20");
        assert_eq!(v["capabilities"]["dml.returning"]["status"], "supported");
        assert_eq!(v["capabilities"]["dml.returning"]["title"], "RETURNING");
        assert_eq!(v["capabilities"]["ddl.other"]["status"], "unknown");
        assert_eq!(v["keywords"]["version"], "8.0.19");
        assert_eq!(v["keywords"]["exact"], false);
        assert_eq!(v["keywords"]["reserved"], json!(["RANK"]));
        let p = specs.profile("e", Version::new(1, 0, 0)).unwrap();
        let v: Value = serde_json::from_str(&p.to_json()).unwrap();
        assert!(v["keywords"].is_null());
    }

    #[test]
    fn rejects_bad_ranges_and_statuses() {
        let bad = [
            r#"{"x": {"support": {"e": [{"since": "8.x", "status": "supported"}]}}}"#,
            r#"{"x": {"support": {"e": [{"status": "maybe"}]}}}"#,
        ];
        for caps in bad {
            let json =
                format!(r#"{{"format_version": 3, "engines": {{}}, "capabilities": {caps}}}"#);
            assert!(
                matches!(Specs::from_bytes(json.as_bytes()), Err(Error::Parse(_))),
                "{caps}"
            );
        }
    }
}
