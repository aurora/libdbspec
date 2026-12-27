//! The built-in functions and data types of a server (database-specs README, "Functions", "Data types"; `dbspecs show
//! functions` / `types`): the lists a client offers as completions, and what the highlighting rules need of them.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::Result;
use crate::forms::{Form, Parens, Part};
use crate::profile::Profile;
use crate::version::{Range, Version, parse_components, parse_version};

/// A parameter of a signature.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SignatureParameter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Box<str>>,
    #[serde(rename = "type")]
    pub ty: Box<str>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub variadic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub within_group: bool,
}

/// One way to call a function: its parameters, or only how many arguments it takes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Signature {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Vec<SignatureParameter>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<Box<str>>,
    /// Exactly this many arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arity: Option<u32>,
    /// At least this many arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_arity: Option<u32>,
}

/// A built-in function (or a construct such as `CAST`) of a server.
#[derive(Clone, Debug)]
pub struct FunctionInfo<'s> {
    pub name: &'s str,
    /// `scalar`, `aggregate`, `window`, `table`, `procedure`.
    pub kinds: &'s [String],
    pub description: Option<&'s str>,
    /// Link to the vendor's documentation.
    pub docs: Option<&'s str>,
    pub notes: &'s [String],
    /// Not meant to be called by users.
    pub internal: bool,
    /// Grammar rather than a function (`CURRENT_DATE`, `CAST(x AS type)`): see `parens`.
    pub construct: bool,
    pub signatures: Vec<&'s Signature>,
    pub(crate) forms: Vec<&'s Form>,
}

/// Whether a function is written with parentheses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FunctionParens {
    Required,
    /// `CURRENT_DATE`
    None,
    /// `CURRENT_TIMESTAMP`, `CURRENT_TIMESTAMP(3)`
    Optional,
}

impl<'s> FunctionInfo<'s> {
    /// From the forms of its call; a function without forms takes parentheses.
    pub fn parens(&self) -> FunctionParens {
        let all = |p: Parens| self.forms.iter().all(|f| f.parens == p);
        if self.forms.is_empty() || all(Parens::Required) {
            FunctionParens::Required
        } else if all(Parens::None) {
            FunctionParens::None
        } else {
            FunctionParens::Optional
        }
    }

    /// The call's syntax where it has its own: `TRIM([{BOTH|LEADING|TRAILING}] [<remstr>] FROM <str>)`.
    pub fn form_texts(&self) -> Vec<&'s str> {
        self.forms.iter().map(|f| f.text.as_ref()).collect()
    }

    fn to_json(&self) -> Value {
        let mut out =
            json!({"name": self.name, "kinds": self.kinds, "signatures": self.signatures});
        for (key, value) in [("description", self.description), ("docs", self.docs)] {
            if let Some(value) = value {
                out[key] = value.into();
            }
        }
        for (key, value) in [("internal", self.internal), ("construct", self.construct)] {
            if value {
                out[key] = true.into();
            }
        }
        if !self.notes.is_empty() {
            out["notes"] = json!(self.notes);
        }
        if !self.forms.is_empty() {
            out["forms"] = self
                .forms
                .iter()
                .map(|f| {
                    let mut form = json!({"text": f.text});
                    let mut values = BTreeMap::new();
                    Part::walk(&f.parts, &mut |p| {
                        if let Part::Param {
                            name, values: v, ..
                        } = p
                            && !v.is_empty()
                        {
                            values.insert(name, v);
                        }
                    });
                    if !values.is_empty() {
                        form["values"] = json!(values);
                    }
                    if !f.notes.is_empty() {
                        form["notes"] = json!(f.notes);
                    }
                    form
                })
                .collect();
        }
        out
    }
}

/// A spelling of a data type on a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeSpelling<'s> {
    pub name: &'s str,
    /// Valid as a column type.
    pub column: bool,
    /// Valid in CAST; `None`: the engine has no CAST.
    pub cast: Option<bool>,
    /// Valid in a STRICT table; `None`: the engine has none.
    pub strict: Option<bool>,
    /// What the server reports for a column of it; `None` for a spelling that is only valid in CAST.
    pub reported: Option<&'s str>,
}

/// A data type of a server.
#[derive(Clone, Debug)]
pub struct TypeInfo<'s> {
    pub name: &'s str,
    pub category: &'s str,
    pub description: Option<&'s str>,
    pub docs: Option<&'s str>,
    pub spellings: Vec<TypeSpelling<'s>>,
    /// The entry's other fields as the bundle has them (`params`, `params_after_word`, `internal`, `notes`).
    details: &'s Map<String, Value>,
}

impl TypeInfo<'_> {
    fn to_json(&self) -> Value {
        let mut out = Value::Object(self.details.clone());
        out["name"] = self.name.into();
        out["category"] = self.category.into();
        for (key, value) in [("description", self.description), ("docs", self.docs)] {
            if let Some(value) = value {
                out[key] = value.into();
            }
        }
        out["spellings"] = self
            .spellings
            .iter()
            .map(|s| {
                let mut v = json!({"name": s.name, "column": s.column, "reported": s.reported});
                for (key, value) in [("cast", s.cast), ("strict", s.strict)] {
                    if let Some(value) = value {
                        v[key] = value.into();
                    }
                }
                v
            })
            .collect();
        out
    }
}

// --- the bundle's data ---

#[derive(Debug)]
struct Spelling {
    name: Box<str>,
    column: Vec<Range>,
    /// `None`: the engine has no CAST; the column ranges count.
    cast: Option<Vec<Range>>,
    strict: Option<Vec<Range>>,
    reported: Vec<(Box<str>, Vec<Range>)>,
}

impl Spelling {
    /// Upper-case words (`DOUBLE`, `PRECISION`).
    fn words(&self) -> Vec<String> {
        self.name
            .split_whitespace()
            .map(str::to_uppercase)
            .collect()
    }
}

#[derive(Debug)]
struct DataType {
    name: Box<str>,
    category: Box<str>,
    description: Option<Box<str>>,
    docs: Option<Box<str>>,
    details: Map<String, Value>,
    spellings: Vec<Spelling>,
}

#[derive(Debug, Default)]
pub(crate) struct TypeList {
    versions: Vec<String>,
    types: Vec<DataType>,
}

#[derive(Debug)]
struct Function {
    name: Box<str>,
    kinds: Vec<String>,
    versions: Vec<Range>,
    description: Option<Box<str>>,
    docs: Option<Box<str>>,
    notes: Vec<String>,
    internal: bool,
    construct: bool,
    /// With their own ranges where these differ from the function's.
    signatures: Vec<(Signature, Option<Vec<Range>>)>,
    forms: Vec<Form>,
}

#[derive(Debug, Default)]
pub(crate) struct FunctionList {
    versions: Vec<String>,
    functions: Vec<Function>,
}

#[derive(Deserialize)]
pub(crate) struct RangeDoc {
    since: Option<String>,
    until: Option<String>,
}

#[derive(Deserialize)]
struct ReportedDoc {
    value: Box<str>,
    #[serde(default)]
    versions: Vec<RangeDoc>,
}

#[derive(Deserialize)]
struct SpellingDoc {
    name: Box<str>,
    #[serde(default)]
    column: Vec<RangeDoc>,
    cast: Option<Vec<RangeDoc>>,
    strict: Option<Vec<RangeDoc>>,
    #[serde(default)]
    reported: Vec<ReportedDoc>,
}

#[derive(Deserialize)]
struct TypeDoc {
    #[serde(default)]
    name: Box<str>,
    #[serde(default)]
    category: Box<str>,
    description: Option<Box<str>>,
    docs: Option<Box<str>>,
    #[serde(default)]
    spellings: Vec<SpellingDoc>,
    #[serde(flatten)]
    details: Map<String, Value>,
}

#[derive(Deserialize)]
pub(crate) struct TypeListDoc {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    types: Vec<TypeDoc>,
}

#[derive(Deserialize)]
struct SignatureDoc {
    #[serde(flatten)]
    signature: Signature,
    versions: Option<Vec<RangeDoc>>,
}

#[derive(Deserialize)]
struct FormDoc {
    text: Box<str>,
    parens: String,
    #[serde(default)]
    parts: Vec<Value>,
    #[serde(default)]
    versions: Vec<RangeDoc>,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct FunctionDoc {
    name: Box<str>,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    versions: Vec<RangeDoc>,
    description: Option<Box<str>>,
    docs: Option<Box<str>>,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    internal: bool,
    #[serde(default)]
    construct: bool,
    #[serde(default)]
    signatures: Vec<SignatureDoc>,
    #[serde(default)]
    forms: Vec<FormDoc>,
}

#[derive(Deserialize)]
pub(crate) struct FunctionListDoc {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    functions: Vec<FunctionDoc>,
}

pub(crate) fn ranges(docs: Vec<RangeDoc>, field: &str) -> Result<Vec<Range>> {
    docs.into_iter()
        .map(|r| Range::parse(r.since.as_deref(), r.until.as_deref(), field))
        .collect()
}

fn in_any(ranges: &[Range], version: Version) -> bool {
    ranges.iter().any(|r| r.contains(version))
}

impl TypeList {
    pub(crate) fn from_doc(engine: &str, doc: TypeListDoc) -> Result<Self> {
        let field = format!("types.{engine}");
        let spelling = |s: SpellingDoc| {
            Ok(Spelling {
                name: s.name,
                column: ranges(s.column, &field)?,
                cast: s.cast.map(|c| ranges(c, &field)).transpose()?,
                strict: s.strict.map(|c| ranges(c, &field)).transpose()?,
                reported: s
                    .reported
                    .into_iter()
                    .map(|r| Ok((r.value, ranges(r.versions, &field)?)))
                    .collect::<Result<_>>()?,
            })
        };
        let types = doc
            .types
            .into_iter()
            .map(|t| {
                Ok(DataType {
                    name: t.name,
                    category: t.category,
                    description: t.description,
                    docs: t.docs,
                    details: t.details,
                    spellings: t
                        .spellings
                        .into_iter()
                        .map(spelling)
                        .collect::<Result<_>>()?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(TypeList {
            versions: doc.versions,
            types,
        })
    }

    /// The tested version whose list stands for `version`.
    fn listed(&self, version: Version) -> Option<Version> {
        listed(&self.versions, version)
    }
}

impl FunctionList {
    pub(crate) fn from_doc(engine: &str, doc: FunctionListDoc) -> Result<Self> {
        let functions = doc
            .functions
            .into_iter()
            .map(|f| {
                let field = format!("functions.{engine}.{}", f.name);
                let forms = f
                    .forms
                    .into_iter()
                    .map(|d| {
                        Ok(Form {
                            text: d.text,
                            parens: Parens::parse(&d.parens, &field)?,
                            parts: Part::parse_all(&d.parts, &field)?,
                            versions: ranges(d.versions, &field)?,
                            notes: d.notes,
                        })
                    })
                    .collect::<Result<_>>()?;
                let signatures = f
                    .signatures
                    .into_iter()
                    .map(|s| {
                        let versions = s.versions.map(|v| ranges(v, &field)).transpose()?;
                        Ok((s.signature, versions))
                    })
                    .collect::<Result<_>>()?;
                Ok(Function {
                    name: f.name,
                    kinds: f.kinds,
                    versions: ranges(f.versions, &field)?,
                    description: f.description,
                    docs: f.docs,
                    notes: f.notes,
                    internal: f.internal,
                    construct: f.construct,
                    signatures,
                    forms,
                })
            })
            .collect::<Result<_>>()?;
        Ok(FunctionList {
            versions: doc.versions,
            functions,
        })
    }

    /// The functions a version has: those of the list that stands for it, and the constructs in force at it.
    fn at(&self, version: Version) -> impl Iterator<Item = (&Function, Version)> {
        let listed = listed(&self.versions, version);
        self.functions.iter().filter_map(move |f| {
            let at = if f.construct { version } else { listed? };
            in_any(&f.versions, at).then_some((f, at))
        })
    }
}

fn listed(versions: &[String], version: Version) -> Option<Version> {
    parse_version(&versions[resolve_listed(versions, version)?], "versions").ok()
}

/// The index of the list for `want` among tested versions, by the rule the type and function lists use (README,
/// "Keyword lists"): the same version; else the closest of the same series (the older one on a tie); else the newest
/// older version.
pub(crate) fn resolve_listed(versions: &[String], want: Version) -> Option<usize> {
    let parsed: Vec<(Vec<u32>, Version)> = versions
        .iter()
        .filter_map(|v| {
            let parts = parse_components(v, "versions").ok()?;
            let version = parse_version(v, "versions").ok()?;
            Some((parts, version))
        })
        .collect();
    if let Some(k) = parsed.iter().position(|(_, v)| *v == want) {
        return Some(k);
    }
    let w = [want.major, want.minor, want.patch];
    let series = |parts: &[u32]| parts.len().saturating_sub(1).max(1);
    let same = parsed
        .iter()
        .enumerate()
        .filter(|(_, (p, _))| p.len() <= 3 && p[..series(p)] == w[..series(p)])
        .min_by_key(|(_, (p, v))| {
            let last = *p.last().expect("a version has components");
            (last.abs_diff(w[series(p).min(2)]), *v)
        });
    if let Some((k, _)) = same {
        return Some(k);
    }
    parsed
        .iter()
        .enumerate()
        .filter(|(_, (_, v))| *v < want)
        .max_by_key(|(_, (_, v))| *v)
        .map(|(k, _)| k)
}

/// What the context rules need of the version's type and function lists; computed once per profile.
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    /// Upper-case words, longest first.
    pub(crate) column_types: Vec<Vec<String>>,
    pub(crate) cast_types: Vec<Vec<String>>,
    pub(crate) functions: HashSet<String>,
}

impl Catalog {
    pub(crate) fn new(
        types: Option<&TypeList>,
        functions: Option<&FunctionList>,
        version: Version,
    ) -> Self {
        let mut catalog = Catalog::default();
        if let Some(list) = types
            && let Some(at) = list.listed(version)
        {
            for s in list.types.iter().flat_map(|t| &t.spellings) {
                let words = s.words();
                let column = in_any(&s.column, at);
                if s.cast.as_ref().map_or(column, |c| in_any(c, at))
                    && !catalog.cast_types.contains(&words)
                {
                    catalog.cast_types.push(words.clone());
                }
                if column && !catalog.column_types.contains(&words) {
                    catalog.column_types.push(words);
                }
            }
            catalog
                .column_types
                .sort_by_key(|w| std::cmp::Reverse(w.len()));
            catalog
                .cast_types
                .sort_by_key(|w| std::cmp::Reverse(w.len()));
        }
        if let Some(list) = functions {
            catalog.functions = list
                .at(version)
                .filter(|(f, _)| f.construct || !f.internal)
                .map(|(f, _)| f.name.to_uppercase())
                .collect();
        }
        catalog
    }

    pub(crate) fn is_plain_type(&self, word: &str) -> bool {
        let fits = |w: &Vec<String>| matches!(w.as_slice(), [one] if one == word);
        self.column_types.iter().any(fits) && self.cast_types.iter().any(fits)
    }

    /// A one-word type that is valid for a column and in CAST.
    pub(crate) fn plain_type(&self) -> Option<&str> {
        self.column_types
            .iter()
            .find(|w| w.len() == 1 && self.cast_types.contains(w))
            .map(|w| w[0].as_str())
    }
}

impl<'s> Profile<'s> {
    /// The built-in functions and constructs of this server, sorted by name; empty where no list applies.
    pub fn functions(&self) -> Vec<FunctionInfo<'s>> {
        let Some(list) = self.specs().function_lists.get(self.engine()) else {
            return Vec::new();
        };
        list.at(self.version())
            .map(|(f, at)| self.function(f, at))
            .collect()
    }

    /// The functions called `name`, ignoring case.
    pub fn functions_named(&self, name: &str) -> Vec<FunctionInfo<'s>> {
        let Some(list) = self.specs().function_lists.get(self.engine()) else {
            return Vec::new();
        };
        let name = name.to_uppercase();
        list.at(self.version())
            .filter(|(f, _)| f.name.to_uppercase() == name)
            .map(|(f, at)| self.function(f, at))
            .collect()
    }

    fn function(&self, f: &'s Function, at: Version) -> FunctionInfo<'s> {
        FunctionInfo {
            name: &f.name,
            kinds: &f.kinds,
            description: f.description.as_deref(),
            docs: f.docs.as_deref(),
            notes: &f.notes,
            internal: f.internal,
            construct: f.construct,
            signatures: f
                .signatures
                .iter()
                .filter(|(_, r)| r.as_ref().is_none_or(|r| in_any(r, at)))
                .map(|(s, _)| s)
                .collect(),
            forms: f
                .forms
                .iter()
                .filter(|form| form.versions.is_empty() || in_any(&form.versions, self.version()))
                .collect(),
        }
    }

    /// The data types of this server with their spellings; empty where no list applies.
    pub fn types(&self) -> Vec<TypeInfo<'s>> {
        let Some(list) = self.specs().type_lists.get(self.engine()) else {
            return Vec::new();
        };
        let Some(at) = list.listed(self.version()) else {
            return Vec::new();
        };
        list.types
            .iter()
            .filter_map(|t| {
                let spellings: Vec<_> = t
                    .spellings
                    .iter()
                    .map(|s| TypeSpelling {
                        name: &s.name,
                        column: in_any(&s.column, at),
                        cast: s.cast.as_ref().map(|c| in_any(c, at)),
                        strict: s.strict.as_ref().map(|c| in_any(c, at)),
                        reported: s
                            .reported
                            .iter()
                            .find(|(_, r)| in_any(r, at))
                            .map(|(v, _)| v.as_ref()),
                    })
                    .filter(|s| s.column || s.cast == Some(true) || s.reported.is_some())
                    .collect();
                (!spellings.is_empty()).then_some(TypeInfo {
                    name: &t.name,
                    category: &t.category,
                    description: t.description.as_deref(),
                    docs: t.docs.as_deref(),
                    spellings,
                    details: &t.details,
                })
            })
            .collect()
    }

    /// The functions called `name` (ignoring case), or all, as JSON, like the `functions` of `dbspecs show functions --json`: `[{"name", "kinds",
    /// "signatures", "forms"?: [{"text", "values"?, "notes"?}], "description"?, "docs"?, "notes"?, "internal"?,
    /// "construct"?}]`.
    pub fn functions_json(&self, name: Option<&str>) -> String {
        let functions = name.map_or_else(|| self.functions(), |n| self.functions_named(n));
        let all: Vec<Value> = functions.iter().map(FunctionInfo::to_json).collect();
        Value::Array(all).to_string()
    }

    /// The data types as JSON, like the `types` of `dbspecs show types --json`: `[{"name", "category", "spellings":
    /// [{"name", "column", "cast"?, "strict"?, "reported"}], "params"?, "description"?, "docs"?, ...}]`.
    pub fn types_json(&self) -> String {
        let all: Vec<Value> = self.types().iter().map(TypeInfo::to_json).collect();
        Value::Array(all).to_string()
    }
}
