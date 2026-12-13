//! Client operations: the implementation for a server and its statements rendered from the templates
//! (database-specs README, "Queries and templates", "Operations").

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::profile::{Profile, Support};
use crate::specs::Specs;
use crate::template::{self, Kind};
use crate::version::Range;

/// A parameter of an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationParameter {
    pub name: String,
    pub kind: Kind,
    pub description: Option<String>,
}

/// How an implementation is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// One rendered statement.
    Template,
    /// Several rendered statements (`steps`), e.g. a table rebuild.
    Emulated,
    /// A client library call (`protocol_call`) instead of SQL.
    Protocol,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Template => "template",
            Method::Emulated => "emulated",
            Method::Protocol => "protocol",
        }
    }
}

/// The result column that holds an operation's text result (DDL).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ResultColumnRef {
    /// 1-based.
    Position(u32),
    Name(String),
}

#[derive(Debug)]
pub(crate) struct Operation {
    title: String,
    description: Option<String>,
    parameters: Vec<OperationParameter>,
    implementations: BTreeMap<String, Vec<Implementation>>,
}

#[derive(Debug)]
struct Implementation {
    range: Range,
    status: Support,
    method: Method,
    /// The templates: `steps`, or the one `template`.
    steps: Vec<String>,
    protocol_call: Option<String>,
    result_column: Option<ResultColumnRef>,
    requires: Vec<String>,
    transactional: Option<bool>,
    caveats: Vec<String>,
    notes: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct OperationDoc {
    title: String,
    #[serde(default)]
    description: Option<String>,
    parameters: Vec<ParameterDoc>,
    implementations: BTreeMap<String, Vec<ImplementationDoc>>,
}

#[derive(Deserialize)]
struct ParameterDoc {
    name: String,
    kind: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct ImplementationDoc {
    since: Option<String>,
    until: Option<String>,
    status: Support,
    #[serde(default)]
    method: Option<Method>,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    steps: Option<Vec<String>>,
    #[serde(default)]
    protocol_call: Option<String>,
    #[serde(default)]
    result_column: Option<ResultColumnRef>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    transactional: Option<bool>,
    #[serde(default)]
    caveats: Vec<String>,
    #[serde(default)]
    notes: Vec<String>,
}

impl Operation {
    pub(crate) fn from_doc(id: &str, doc: OperationDoc) -> Result<Self> {
        let parameters = doc
            .parameters
            .into_iter()
            .map(|p| {
                let kind = Kind::parse(&p.kind).ok_or_else(|| {
                    Error::Parse(format!(
                        "operations.{id}.parameters.{}: unknown kind {:?}",
                        p.name, p.kind
                    ))
                })?;
                Ok(OperationParameter {
                    name: p.name,
                    kind,
                    description: p.description,
                })
            })
            .collect::<Result<_>>()?;
        let implementations = doc
            .implementations
            .into_iter()
            .map(|(engine, list)| {
                let list = list
                    .into_iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let field = format!("operations.{id}.implementations.{engine}[{i}]");
                        Ok(Implementation {
                            range: Range::parse(d.since.as_deref(), d.until.as_deref(), &field)?,
                            status: d.status,
                            method: d.method.unwrap_or(Method::Template),
                            steps: d
                                .steps
                                .or_else(|| d.template.map(|t| vec![t]))
                                .unwrap_or_default(),
                            protocol_call: d.protocol_call,
                            result_column: d.result_column,
                            requires: d.requires,
                            transactional: d.transactional,
                            caveats: d.caveats,
                            notes: d.notes,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok((engine, list))
            })
            .collect::<Result<_>>()?;
        Ok(Operation {
            title: doc.title,
            description: doc.description,
            parameters,
            implementations,
        })
    }
}

/// An operation for one server: its parameters and the implementation that applies.
#[derive(Clone, Debug)]
pub struct OperationImpl<'s> {
    profile: Profile<'s>,
    id: &'s str,
    op: &'s Operation,
    imp: &'s Implementation,
}

impl Specs {
    /// An operation's title, `None` for an id that is not in the bundle.
    pub fn operation_title(&self, id: &str) -> Option<&str> {
        self.operations.get(id).map(|o| o.title.as_str())
    }
}

impl<'s> Profile<'s> {
    /// The operation `id` for this server: the last implementation of the engine whose range contains the
    /// version. Fails with `NotFound` for an id that is not in the bundle and `NoVariant` where none applies or
    /// its status is unsupported / unknown.
    pub fn operation(&self, id: &str) -> Result<OperationImpl<'s>> {
        let (id, op) = self
            .specs()
            .operations
            .get_key_value(id)
            .ok_or_else(|| Error::NotFound(format!("operation {id:?}")))?;
        let imp = op
            .implementations
            .get(self.engine())
            .and_then(|list| list.iter().rev().find(|i| i.range.contains(self.version())))
            .filter(|i| matches!(i.status, Support::Supported | Support::Partial))
            .ok_or_else(|| {
                Error::NoVariant(format!(
                    "operation {id} not available for {} {}",
                    self.engine(),
                    self.version()
                ))
            })?;
        Ok(OperationImpl {
            profile: self.clone(),
            id,
            op,
            imp,
        })
    }
}

/// `[+-]?[0-9]+`.
fn is_integer(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

impl<'s> OperationImpl<'s> {
    pub fn id(&self) -> &'s str {
        self.id
    }

    pub fn title(&self) -> &'s str {
        &self.op.title
    }

    pub fn description(&self) -> Option<&'s str> {
        self.op.description.as_deref()
    }

    pub fn parameters(&self) -> &'s [OperationParameter] {
        &self.op.parameters
    }

    /// `Supported` or `Partial` (the others are not available).
    pub fn status(&self) -> Support {
        self.imp.status
    }

    pub fn method(&self) -> Method {
        self.imp.method
    }

    /// The templates as the bundle has them (empty for `Method::Protocol`).
    pub fn templates(&self) -> &'s [String] {
        &self.imp.steps
    }

    /// For `Method::Protocol`: the client library call.
    pub fn protocol_call(&self) -> Option<&'s str> {
        self.imp.protocol_call.as_deref()
    }

    /// Where the text result is (by name or 1-based position) in the last statement's result.
    pub fn result_column(&self) -> Option<&'s ResultColumnRef> {
        self.imp.result_column.as_ref()
    }

    /// Parameters that must be set.
    pub fn requires(&self) -> &'s [String] {
        &self.imp.requires
    }

    /// Whether the effect can be rolled back inside a transaction, where known.
    pub fn transactional(&self) -> Option<bool> {
        self.imp.transactional
    }

    pub fn caveats(&self) -> &'s [String] {
        &self.imp.caveats
    }

    pub fn notes(&self) -> &'s [String] {
        &self.imp.notes
    }

    /// The operation as JSON: `{"id", "title", "description"?, "parameters": [{"name", "kind"}], "status",
    /// "method", "templates": [text], "protocol_call"?, "result_column"?, "requires": [name], "transactional"?,
    /// "caveats": [text], "notes": [text]}`.
    pub fn info_json(&self) -> String {
        let parameters: Vec<Value> = self
            .op
            .parameters
            .iter()
            .map(|p| json!({"name": p.name, "kind": p.kind.as_str()}))
            .collect();
        let mut out = json!({
            "id": self.id,
            "title": self.op.title,
            "parameters": parameters,
            "status": self.imp.status.as_str(),
            "method": self.imp.method.as_str(),
            "templates": self.imp.steps,
            "requires": self.imp.requires,
            "caveats": self.imp.caveats,
            "notes": self.imp.notes,
        });
        if let Some(d) = &self.op.description {
            out["description"] = json!(d);
        }
        if let Some(call) = &self.imp.protocol_call {
            out["protocol_call"] = json!(call);
        }
        match &self.imp.result_column {
            Some(ResultColumnRef::Position(n)) => out["result_column"] = json!(n),
            Some(ResultColumnRef::Name(n)) => out["result_column"] = json!(n),
            None => {}
        }
        if let Some(t) = self.imp.transactional {
            out["transactional"] = json!(t);
        }
        out.to_string()
    }

    /// The statements to send in order, each on its own. `params` are text: a boolean is `true` or `false`, an
    /// integer `[+-]?[0-9]+`; a parameter is set if present and not empty (a boolean: `true`). Fails with
    /// `InvalidValue` for an unknown name, a value its kind cannot take, a required or used parameter that is
    /// not set, and `InvalidArgument` for a protocol call (no SQL). Steps that render to whitespace are left out.
    pub fn render(&self, params: &[(&str, &str)]) -> Result<Vec<String>> {
        if self.imp.method == Method::Protocol {
            return Err(Error::InvalidArgument(format!(
                "operation {} is a protocol call ({}), not SQL",
                self.id,
                self.imp.protocol_call.as_deref().unwrap_or("?")
            )));
        }
        let lexical = self.profile.lexical()?;
        let mut values = BTreeMap::new();
        for (name, value) in params {
            let param = self
                .op
                .parameters
                .iter()
                .find(|p| p.name == *name)
                .ok_or_else(|| {
                    Error::InvalidValue(format!("operation {} has no parameter {name:?}", self.id))
                })?;
            let value = match param.kind {
                Kind::Boolean => match *value {
                    "true" => template::Value::Bool(true),
                    "false" => continue,
                    _ => {
                        return Err(Error::InvalidValue(format!(
                            "parameter {name}: a boolean is true or false, not {value:?}"
                        )));
                    }
                },
                _ if value.is_empty() => continue,
                Kind::Integer if !is_integer(value) => {
                    return Err(Error::InvalidValue(format!(
                        "parameter {name}: not an integer: {value:?}"
                    )));
                }
                kind => template::Value::Text(kind.quote(
                    lexical,
                    value,
                    self.profile.version(),
                    self.profile.settings(),
                )?),
            };
            values.insert(param.name.clone(), value);
        }
        if let Some(name) = self.imp.requires.iter().find(|n| !values.contains_key(*n)) {
            return Err(Error::InvalidValue(format!(
                "template parameter missing: {name}"
            )));
        }
        let mut out = Vec::with_capacity(self.imp.steps.len());
        for step in &self.imp.steps {
            let sql = template::render(step, &values)?;
            if !sql.trim().is_empty() {
                out.push(sql);
            }
        }
        Ok(out)
    }

    /// The rendered statements as JSON, like `rendered` in `dbspecs show operation ... --param --json`:
    /// `{"statements": [sql]}`.
    pub fn render_json(&self, params: &[(&str, &str)]) -> Result<String> {
        Ok(json!({"statements": self.render(params)?}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Specs, Version};

    /// One engine, one operation with overlapping implementations, a `requires` the template does not use bare,
    /// an unsupported range and a protocol call.
    fn specs() -> Specs {
        Specs::from_bytes(
            br#"{"format_version": 3, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [{"open": "`", "close": "`", "escape": ["double"]}],
                                    "preferred_quote": "`", "word_pattern": "[a-z_]+"},
                    "strings": [{"kind": "string", "open": "'", "close": "'", "escape": ["double"]}],
                    "statements": {"terminator": ";"}}},
                "operations": {"o": {"id": "o", "title": "O",
                    "parameters": [{"name": "t", "kind": "qualified-identifier"},
                                   {"name": "n", "kind": "integer"},
                                   {"name": "v", "kind": "string-literal"},
                                   {"name": "c", "kind": "boolean"}],
                    "implementations": {"e": [
                        {"status": "supported", "template": "OLD {{t}}"},
                        {"since": "2", "status": "partial", "requires": ["n"], "method": "emulated",
                         "steps": ["A {{t}}{{#c}} CASCADE{{/c}}", "{{#n}}B {{n}}{{/n}}", "{{#v}}C {{v}}{{/v}}"],
                         "result_column": 2, "transactional": false},
                        {"since": "5", "status": "unsupported"},
                        {"since": "6", "status": "supported", "method": "protocol", "protocol_call": "p()"}]}}}}"#,
        )
        .unwrap()
    }

    fn render(major: u32, params: &[(&str, &str)]) -> Result<Vec<String>> {
        let specs = specs();
        let profile = specs.profile("e", Version::new(major, 0, 0)).unwrap();
        profile.operation("o")?.render(params)
    }

    #[test]
    fn the_last_matching_implementation_wins() {
        assert_eq!(render(1, &[("t", "x")]).unwrap(), ["OLD `x`"]);
        assert_eq!(
            render(3, &[("t", "s.x"), ("n", "-4"), ("c", "true"), ("v", "a'b")]).unwrap(),
            ["A `s`.`x` CASCADE", "B -4", "C 'a''b'"]
        );
        assert!(matches!(render(5, &[]), Err(Error::NoVariant(_))));
        assert!(matches!(render(6, &[]), Err(Error::InvalidArgument(_))));
    }

    #[test]
    fn requires_unset_and_bad_values() {
        // n is only used in a section, but required: missing or empty fails.
        assert!(matches!(
            render(3, &[("t", "x")]),
            Err(Error::InvalidValue(_))
        ));
        assert!(matches!(
            render(3, &[("t", "x"), ("n", "")]),
            Err(Error::InvalidValue(_))
        ));
        // false and empty values are not set; empty steps are left out.
        assert_eq!(
            render(3, &[("t", "x"), ("n", "1"), ("c", "false"), ("v", "")]).unwrap(),
            ["A `x`", "B 1"]
        );
        for bad in [[("n", "1 OR 1")], [("c", "1")], [("zz", "1")]] {
            let mut params = vec![("t", "x"), ("n", "1")];
            params.retain(|(k, _)| *k != bad[0].0);
            params.push(bad[0]);
            assert!(
                matches!(render(3, &params), Err(Error::InvalidValue(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn info() {
        let specs = specs();
        let profile = specs.profile("e", Version::new(3, 0, 0)).unwrap();
        let op = profile.operation("o").unwrap();
        assert_eq!(op.status(), Support::Partial);
        assert_eq!(op.method(), Method::Emulated);
        assert_eq!(op.result_column(), Some(&ResultColumnRef::Position(2)));
        let info: Value = serde_json::from_str(&op.info_json()).unwrap();
        assert_eq!(info["templates"].as_array().unwrap().len(), 3);
        assert_eq!(info["parameters"][0]["kind"], "qualified-identifier");
        assert_eq!(info["transactional"], false);
        assert!(matches!(profile.operation("nope"), Err(Error::NotFound(_))));
    }

    #[test]
    fn integers() {
        for ok in ["0", "42", "-1", "+7", "007"] {
            assert!(is_integer(ok), "{ok}");
        }
        for bad in ["", "-", "1.5", "1 ", "0x1", "1;DROP", "١"] {
            assert!(!is_integer(bad), "{bad}");
        }
    }
}
