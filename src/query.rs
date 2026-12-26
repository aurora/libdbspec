//! Query contracts: the variant for a server, its SQL with inline parameters and placeholders, and the
//! transform of raw rows (database-specs README, "Queries and templates").

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::profile::Profile;
use crate::specs::Specs;
use crate::template;
use crate::version::Range;

/// The type of a parameter or result column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueType {
    String,
    Integer,
    Boolean,
}

impl ValueType {
    pub fn as_str(self) -> &'static str {
        match self {
            ValueType::String => "string",
            ValueType::Integer => "integer",
            ValueType::Boolean => "boolean",
        }
    }
}

/// A query parameter.
#[derive(Clone, Debug, Deserialize)]
pub struct QueryParameter {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: ValueType,
}

/// A column of the contract's result.
#[derive(Clone, Debug, Deserialize)]
pub struct ResultColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: ValueType,
    pub nullable: bool,
    /// The values a string column can have, if limited.
    #[serde(default, rename = "enum")]
    pub values: Vec<String>,
}

/// A value: a parameter, or a cell of a transformed row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Null,
    Text(String),
    Integer(i64),
    Boolean(bool),
}

impl Cell {
    fn to_json(&self) -> Value {
        match self {
            Cell::Null => Value::Null,
            Cell::Text(t) => json!(t),
            Cell::Integer(i) => json!(i),
            Cell::Boolean(b) => json!(b),
        }
    }

    /// As text for a template: `None` for null; booleans and integers as written in SQL.
    fn as_text(&self) -> Option<String> {
        match self {
            Cell::Null => None,
            Cell::Text(t) => Some(t.clone()),
            Cell::Integer(i) => Some(i.to_string()),
            Cell::Boolean(b) => Some(if *b { "1" } else { "0" }.to_owned()),
        }
    }
}

/// A `:name` placeholder in rendered SQL; offsets in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placeholder {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// How a driver writes placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceholderStyle {
    /// The text alone for every placeholder (`?`); values in order of occurrence, a name used twice twice.
    Positional(String),
    /// The text and a number (`$1`); names numbered in order of first occurrence.
    Numbered(String),
    /// The text and the name (`:name`, `@name`).
    Named(String),
}

/// A variant's SQL with inline parameters substituted, and where its placeholders are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedQuery {
    pub sql: String,
    pub placeholders: Vec<Placeholder>,
}

impl RenderedQuery {
    /// The SQL in a driver's placeholder style, and the parameter names in the order the driver takes the
    /// values.
    pub fn bind(&self, style: &PlaceholderStyle) -> (String, Vec<String>) {
        let mut sql = String::with_capacity(self.sql.len());
        let mut order: Vec<String> = Vec::new();
        let mut pos = 0;
        for p in &self.placeholders {
            sql.push_str(&self.sql[pos..p.start]);
            match style {
                PlaceholderStyle::Positional(text) => {
                    sql.push_str(text);
                    order.push(p.name.clone());
                }
                PlaceholderStyle::Numbered(text) => {
                    let n = match order.iter().position(|n| *n == p.name) {
                        Some(i) => i + 1,
                        None => {
                            order.push(p.name.clone());
                            order.len()
                        }
                    };
                    sql.push_str(&format!("{text}{n}"));
                }
                PlaceholderStyle::Named(text) => {
                    sql.push_str(text);
                    sql.push_str(&p.name);
                    if !order.contains(&p.name) {
                        order.push(p.name.clone());
                    }
                }
            }
            pos = p.end;
        }
        sql.push_str(&self.sql[pos..]);
        (sql, order)
    }

    /// Like `rendered` in `dbspecs show query ... --param --json`: `{"sql", "placeholders": [{"name", "start",
    /// "end"}]}`.
    pub fn to_json(&self) -> String {
        let placeholders: Vec<Value> = self
            .placeholders
            .iter()
            .map(|p| json!({"name": p.name, "start": p.start, "end": p.end}))
            .collect();
        json!({"sql": self.sql, "placeholders": placeholders}).to_string()
    }
}

// --- the bundle's documents ---

#[derive(Debug)]
pub(crate) struct Query {
    pub(crate) title: String,
    pub(crate) parameters: Vec<QueryParameter>,
    pub(crate) columns: Vec<ResultColumn>,
    pub(crate) variants: Vec<Variant>,
    pub(crate) not_applicable: BTreeMap<String, String>,
}

#[derive(Debug)]
pub(crate) struct Variant {
    pub(crate) engine: String,
    pub(crate) range: Range,
    pub(crate) sql: String,
    pub(crate) inline: BTreeMap<String, template::Kind>,
    /// One rule per contract column, in their order.
    pub(crate) transform: Option<Vec<Rule>>,
    /// (name, raw column).
    pub(crate) extra: Vec<(String, String)>,
    /// `pivot`: (name column, value column); name / value rows are folded into one raw row first.
    pub(crate) pivot: Option<(String, String)>,
}

#[derive(Debug)]
pub(crate) enum Rule {
    Column {
        column: String,
        op: ColumnOp,
        /// `null_if`: a raw value equal to it is NULL, before `op`.
        null_if: Option<String>,
    },
    Param(String),
    Const(Cell),
    RowNumber,
}

#[derive(Debug)]
pub(crate) enum ColumnOp {
    Raw,
    Map(BTreeMap<String, Option<String>>),
    Equals(String),
    Contains(String),
    EmptyAsNull,
}

#[derive(Deserialize)]
pub(crate) struct QueryDoc {
    #[serde(default)]
    title: String,
    #[serde(default)]
    parameters: Vec<QueryParameter>,
    result: ResultDoc,
    variants: Vec<VariantDoc>,
    #[serde(default)]
    not_applicable: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct ResultDoc {
    columns: Vec<ResultColumn>,
}

#[derive(Deserialize)]
struct VariantDoc {
    engine: String,
    since: Option<String>,
    until: Option<String>,
    sql: String,
    #[serde(default)]
    inline_parameters: BTreeMap<String, String>,
    transform: Option<BTreeMap<String, Map<String, Value>>>,
    #[serde(default)]
    extra_columns: Vec<ExtraDoc>,
    pivot: Option<PivotDoc>,
}

#[derive(Deserialize)]
struct PivotDoc {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct ExtraDoc {
    name: String,
    column: String,
}

fn rule(doc: &Map<String, Value>, field: &str) -> Result<Rule> {
    let text = |key: &str| -> Result<String> {
        doc[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Parse(format!("{field}.{key}: not a string")))
    };
    if doc.contains_key("column") {
        let column = text("column")?;
        let op = if let Some(map) = doc.get("map") {
            let map = map
                .as_object()
                .ok_or_else(|| Error::Parse(format!("{field}.map: not an object")))?;
            ColumnOp::Map(
                map.iter()
                    .map(|(k, v)| match v {
                        Value::Null => Ok((k.clone(), None)),
                        Value::String(s) => Ok((k.clone(), Some(s.clone()))),
                        _ => Err(Error::Parse(format!(
                            "{field}.map.{k}: not a string or null"
                        ))),
                    })
                    .collect::<Result<_>>()?,
            )
        } else if doc.contains_key("equals") {
            ColumnOp::Equals(text("equals")?)
        } else if doc.contains_key("contains") {
            ColumnOp::Contains(text("contains")?)
        } else if doc.get("empty_as_null") == Some(&Value::Bool(true)) {
            ColumnOp::EmptyAsNull
        } else {
            ColumnOp::Raw
        };
        let null_if = doc
            .contains_key("null_if")
            .then(|| text("null_if"))
            .transpose()?;
        return Ok(Rule::Column {
            column,
            op,
            null_if,
        });
    }
    if doc.contains_key("param") {
        return Ok(Rule::Param(text("param")?));
    }
    if let Some(value) = doc.get("const") {
        return Ok(Rule::Const(match value {
            Value::Null => Cell::Null,
            Value::String(s) => Cell::Text(s.clone()),
            Value::Bool(b) => Cell::Boolean(*b),
            Value::Number(n) => Cell::Integer(
                n.as_i64()
                    .ok_or_else(|| Error::Parse(format!("{field}.const: not an integer")))?,
            ),
            _ => return Err(Error::Parse(format!("{field}.const: unsupported value"))),
        }));
    }
    if doc.get("row_number") == Some(&Value::Bool(true)) {
        return Ok(Rule::RowNumber);
    }
    Err(Error::Parse(format!("{field}: unknown transform rule")))
}

impl Query {
    pub(crate) fn from_doc(id: &str, doc: QueryDoc) -> Result<Self> {
        let variants = doc
            .variants
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let field = format!("queries.{id}.variants[{i}]");
                let inline = v
                    .inline_parameters
                    .into_iter()
                    .map(|(name, kind)| {
                        let kind = template::Kind::parse(&kind).ok_or_else(|| {
                            Error::Parse(format!(
                                "{field}.inline_parameters.{name}: unknown {kind:?}"
                            ))
                        })?;
                        Ok((name, kind))
                    })
                    .collect::<Result<_>>()?;
                let transform = v
                    .transform
                    .map(|mut rules| {
                        let out = doc
                            .result
                            .columns
                            .iter()
                            .map(|c| {
                                let r = rules.remove(&c.name).ok_or_else(|| {
                                    Error::Parse(format!(
                                        "{field}.transform: no rule for {:?}",
                                        c.name
                                    ))
                                })?;
                                rule(&r, &format!("{field}.transform.{}", c.name))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        match rules.keys().next() {
                            Some(extra) => Err(Error::Parse(format!(
                                "{field}.transform.{extra}: not a contract column"
                            ))),
                            None => Ok(out),
                        }
                    })
                    .transpose()?;
                Ok(Variant {
                    range: Range::parse(v.since.as_deref(), v.until.as_deref(), &field)?,
                    engine: v.engine,
                    sql: v.sql,
                    inline,
                    transform,
                    extra: v
                        .extra_columns
                        .into_iter()
                        .map(|e| (e.name, e.column))
                        .collect(),
                    pivot: v.pivot.map(|p| (p.name, p.value)),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Query {
            title: doc.title,
            parameters: doc.parameters,
            columns: doc.result.columns,
            variants,
            not_applicable: doc.not_applicable,
        })
    }
}

// --- the variant for a server ---

impl Profile<'_> {
    /// The `:name` placeholders of `sql` (database-specs README, "Queries and templates"): outside quoted
    /// identifiers, strings and comments, a `:` not directly after `:` or a name character, then a name.
    pub fn placeholders(&self, sql: &str) -> Result<Vec<Placeholder>> {
        let mut opaque = vec![false; sql.len()];
        for t in self.tokens(sql)? {
            if matches!(
                t.kind,
                TokenKind::Comment | TokenKind::String | TokenKind::Identifier
            ) {
                opaque[t.start..t.end].fill(true);
            }
        }
        let bytes = sql.as_bytes();
        let visible = |i: usize| i < bytes.len() && !opaque[i];
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let after_name =
                i > 0 && visible(i - 1) && (bytes[i - 1] == b':' || is_name(bytes[i - 1]));
            if bytes[i] == b':'
                && visible(i)
                && !after_name
                && visible(i + 1)
                && is_name_start(bytes[i + 1])
            {
                let mut end = i + 2;
                while visible(end) && is_name(bytes[end]) {
                    end += 1;
                }
                out.push(Placeholder {
                    name: sql[i + 1..end].to_owned(),
                    start: i,
                    end,
                });
                i = end;
            } else {
                i += 1;
            }
        }
        Ok(out)
    }
}

/// A query for one server: the contract and the variant that applies.
#[derive(Clone, Debug)]
pub struct QueryVariant<'s> {
    profile: Profile<'s>,
    id: &'s str,
    query: &'s Query,
    variant: &'s Variant,
}

impl Specs {
    /// A query contract's title, `None` for an id that is not in the bundle.
    pub fn query_title(&self, id: &str) -> Option<&str> {
        self.queries.get(id).map(|q| q.title.as_str())
    }
}

impl<'s> Profile<'s> {
    /// The query `id` for this server: the last variant of the engine whose range contains the version. Fails
    /// with `NotFound` for an id that is not in the bundle and `NoVariant` where none applies (a gap, or the
    /// engine lacks the feature: `not_applicable`).
    pub fn query(&self, id: &str) -> Result<QueryVariant<'s>> {
        let (id, query) = self
            .specs()
            .queries
            .get_key_value(id)
            .ok_or_else(|| Error::NotFound(format!("query {id:?}")))?;
        let variant = query
            .variants
            .iter()
            .rev()
            .find(|v| v.engine == self.engine() && v.range.contains(self.version()))
            .ok_or_else(|| {
                let why = match query.not_applicable.get(self.engine()) {
                    Some(reason) => format!("not applicable: {reason}"),
                    None => "a gap in the specs".to_owned(),
                };
                Error::NoVariant(format!(
                    "query {id} for {} {} ({why})",
                    self.engine(),
                    self.version()
                ))
            })?;
        Ok(QueryVariant {
            profile: self.clone(),
            id,
            query,
            variant,
        })
    }
}

fn typed(param: &QueryParameter, value: &str) -> Result<Cell> {
    match param.ty {
        ValueType::String => Ok(Cell::Text(value.to_owned())),
        ValueType::Integer => value.trim().parse().map(Cell::Integer).map_err(|_| {
            Error::InvalidValue(format!(
                "parameter {}: {value:?} is not an integer",
                param.name
            ))
        }),
        ValueType::Boolean => match value.to_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(Cell::Boolean(true)),
            "0" | "false" | "no" | "off" | "" => Ok(Cell::Boolean(false)),
            _ => Err(Error::InvalidValue(format!(
                "parameter {}: {value:?} is not a boolean",
                param.name
            ))),
        },
    }
}

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whitespace as the lexer defines it (Unicode `White_Space`).
fn split_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(char::is_whitespace).filter(|w| !w.is_empty())
}

impl<'s> QueryVariant<'s> {
    pub fn id(&self) -> &'s str {
        self.id
    }

    pub fn title(&self) -> &'s str {
        &self.query.title
    }

    pub fn parameters(&self) -> &'s [QueryParameter] {
        &self.query.parameters
    }

    /// The contract's columns.
    pub fn columns(&self) -> &'s [ResultColumn] {
        &self.query.columns
    }

    /// Names of the engine-specific columns a transform adds after the contract's.
    pub fn extra_columns(&self) -> Vec<&'s str> {
        self.variant.extra.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// The variant's SQL as the bundle has it (`{{name}}` for inline parameters, `:name` placeholders).
    pub fn sql(&self) -> &'s str {
        &self.variant.sql
    }

    /// Whether the SQL returns engine-native rows that `transform` turns into the contract's.
    pub fn has_transform(&self) -> bool {
        self.variant.transform.is_some()
    }

    /// The query as JSON: `{"id", "title", "parameters": [{"name", "type"}], "columns": [{"name", "type",
    /// "nullable", "enum"?}], "extra_columns": [name], "inline_parameters": [name], "transform": bool, "sql"}`.
    pub fn info_json(&self) -> String {
        let parameters: Vec<Value> = self
            .query
            .parameters
            .iter()
            .map(|p| json!({"name": p.name, "type": p.ty.as_str()}))
            .collect();
        let columns: Vec<Value> = self
            .query
            .columns
            .iter()
            .map(|c| {
                let mut col =
                    json!({"name": c.name, "type": c.ty.as_str(), "nullable": c.nullable});
                if !c.values.is_empty() {
                    col["enum"] = json!(c.values);
                }
                col
            })
            .collect();
        json!({
            "id": self.id,
            "title": self.query.title,
            "parameters": parameters,
            "columns": columns,
            "extra_columns": self.extra_columns(),
            "inline_parameters": self.variant.inline.keys().collect::<Vec<_>>(),
            "transform": self.has_transform(),
            "sql": self.variant.sql,
        })
        .to_string()
    }

    /// Typed parameters; unknown names fail.
    fn params(&self, params: &[(&str, &str)]) -> Result<BTreeMap<String, Cell>> {
        params
            .iter()
            .map(|(name, value)| {
                let param = self
                    .query
                    .parameters
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| {
                        Error::InvalidValue(format!("query {} has no parameter {name:?}", self.id))
                    })?;
                Ok((param.name.clone(), typed(param, value)?))
            })
            .collect()
    }

    /// The SQL with the inline parameters quoted and substituted, and its placeholders. `params` are text,
    /// read per the parameter's type; only the inline ones are needed here.
    pub fn render(&self, params: &[(&str, &str)]) -> Result<RenderedQuery> {
        let params = self.params(params)?;
        let sql = if self.variant.inline.is_empty() {
            self.variant.sql.clone()
        } else {
            let lexical = self.profile.lexical()?;
            let mut values = BTreeMap::new();
            for (name, kind) in &self.variant.inline {
                let value = params
                    .get(name)
                    .and_then(Cell::as_text)
                    .ok_or_else(|| Error::InvalidValue(format!("parameter {name} missing")))?;
                let quoted = kind.quote(
                    lexical,
                    &value,
                    self.profile.version(),
                    self.profile.settings(),
                )?;
                values.insert(name.clone(), template::Value::Text(quoted));
            }
            template::render(&self.variant.sql, &values)?
        };
        let placeholders = self.profile.placeholders(&sql)?;
        Ok(RenderedQuery { sql, placeholders })
    }

    /// The contract rows (and extra columns) from raw rows, per the variant's transform. `columns` names the raw
    /// columns, each row has one value per column (text, or `None` for NULL). Fails with `InvalidArgument` for a
    /// variant without a transform (its SQL returns the contract's columns), `InvalidValue` for a row that does
    /// not fit.
    pub fn transform(
        &self,
        params: &[(&str, &str)],
        columns: &[&str],
        rows: &[Vec<Option<&str>>],
    ) -> Result<Vec<Vec<Cell>>> {
        let rules = self.variant.transform.as_ref().ok_or_else(|| {
            Error::InvalidArgument(format!(
                "query {} has no transform for {} {}",
                self.id,
                self.profile.engine(),
                self.profile.version()
            ))
        })?;
        let params = self.params(params)?;
        let folded;
        let (columns, rows) = match &self.variant.pivot {
            Some((name, value)) => {
                folded = pivot(name, value, columns, rows)?;
                (&folded.0[..], &folded.1[..])
            }
            None => (columns, rows),
        };
        // With a pivot, a name the engine does not report reads as NULL.
        let pivoted = self.variant.pivot.is_some();
        let index = |name: &str| -> Result<Option<usize>> {
            match columns.iter().position(|c| *c == name) {
                Some(k) => Ok(Some(k)),
                None if pivoted => Ok(None),
                None => Err(Error::InvalidValue(format!(
                    "raw rows have no column {name:?}"
                ))),
            }
        };
        let mut out = Vec::with_capacity(rows.len());
        for (n, raw) in rows.iter().enumerate() {
            if raw.len() != columns.len() {
                return Err(Error::InvalidArgument(format!(
                    "raw row {} has {} values for {} columns",
                    n + 1,
                    raw.len(),
                    columns.len()
                )));
            }
            let mut row = Vec::with_capacity(rules.len() + self.variant.extra.len());
            for (col, rule) in self.query.columns.iter().zip(rules) {
                let cell = match rule {
                    Rule::Column {
                        column,
                        op,
                        null_if,
                    } => {
                        let value = index(column)?.and_then(|k| raw[k]);
                        let value = value.filter(|v| null_if.as_deref() != Some(*v));
                        let cell = match op {
                            ColumnOp::Raw => value.map_or(Cell::Null, |v| Cell::Text(v.to_owned())),
                            ColumnOp::EmptyAsNull => match value {
                                None | Some("") => Cell::Null,
                                Some(v) => Cell::Text(v.to_owned()),
                            },
                            ColumnOp::Map(map) => {
                                let mapped = value.and_then(|v| map.get(v)).ok_or_else(|| {
                                    Error::InvalidValue(format!(
                                        "{}: raw value {value:?} of {column} not in map",
                                        col.name
                                    ))
                                })?;
                                mapped.clone().map_or(Cell::Null, Cell::Text)
                            }
                            ColumnOp::Equals(text) => Cell::Boolean(value == Some(text.as_str())),
                            ColumnOp::Contains(word) => Cell::Boolean(
                                value.is_some_and(|v| split_words(v).any(|w| w == word)),
                            ),
                        };
                        match (col.ty, cell) {
                            (ValueType::Integer, Cell::Text(t)) => {
                                let digits = t.strip_prefix(['+', '-']).unwrap_or(&t);
                                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit())
                                {
                                    return Err(Error::InvalidValue(format!(
                                        "{}: {t:?} is not a decimal integer",
                                        col.name
                                    )));
                                }
                                Cell::Integer(t.parse().map_err(|_| {
                                    Error::InvalidValue(format!(
                                        "{}: {t:?} is out of range",
                                        col.name
                                    ))
                                })?)
                            }
                            (_, cell) => cell,
                        }
                    }
                    Rule::Param(name) => params.get(name).cloned().ok_or_else(|| {
                        Error::InvalidValue(format!("{}: parameter {name} missing", col.name))
                    })?,
                    Rule::Const(cell) => cell.clone(),
                    Rule::RowNumber => Cell::Integer(n as i64 + 1),
                };
                row.push(cell);
            }
            for (_, column) in &self.variant.extra {
                let value = index(column)?.and_then(|k| raw[k]);
                row.push(value.map_or(Cell::Null, |v| Cell::Text(v.to_owned())));
            }
            out.push(row);
        }
        Ok(out)
    }

    /// `transform` with JSON: raw rows `[{"column": "text" | null, ...}]` in, contract rows `[{"name": value,
    /// ...}]` out (contract columns, then extra columns), like `rows` in `dbspecs show query ... --rows --json`.
    pub fn transform_json(&self, params: &[(&str, &str)], raw_rows: &str) -> Result<String> {
        let raw: Vec<Map<String, Value>> = serde_json::from_str(raw_rows)
            .map_err(|e| Error::InvalidArgument(format!("raw rows: {e}")))?;
        let mut columns: Vec<&str> = Vec::new();
        for row in &raw {
            for key in row.keys() {
                if !columns.contains(&key.as_str()) {
                    columns.push(key);
                }
            }
        }
        let mut rows = Vec::with_capacity(raw.len());
        for (n, row) in raw.iter().enumerate() {
            let values = columns
                .iter()
                .map(|c| match row.get(*c) {
                    Some(Value::String(s)) => Ok(Some(s.as_str())),
                    Some(Value::Null) => Ok(None),
                    Some(_) => Err(Error::InvalidArgument(format!(
                        "raw row {}: {c}: values are text or null",
                        n + 1
                    ))),
                    None => Err(Error::InvalidValue(format!(
                        "raw row {} has no column {c:?}",
                        n + 1
                    ))),
                })
                .collect::<Result<Vec<_>>>()?;
            rows.push(values);
        }
        let names: Vec<&str> = self
            .query
            .columns
            .iter()
            .map(|c| c.name.as_str())
            .chain(self.extra_columns())
            .collect();
        let out: Vec<Value> = self
            .transform(params, &columns, &rows)?
            .into_iter()
            .map(|row| {
                Value::Object(
                    names
                        .iter()
                        .zip(row)
                        .map(|(n, c)| ((*n).to_owned(), c.to_json()))
                        .collect(),
                )
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }
}

/// Name / value rows folded into one raw row (`pivot`, README "Queries and templates", "Pivot"): the name column's
/// value of each row is a column holding the value column's value. Names compare exactly; no rows give no row; a
/// NULL name or a name twice fails with `InvalidValue`.
#[allow(clippy::type_complexity)]
fn pivot<'r>(
    name: &str,
    value: &str,
    columns: &[&str],
    rows: &[Vec<Option<&'r str>>],
) -> Result<(Vec<&'r str>, Vec<Vec<Option<&'r str>>>)> {
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let at = |col: &str| {
        columns
            .iter()
            .position(|c| *c == col)
            .ok_or_else(|| Error::InvalidValue(format!("pivot: raw rows have no column {col:?}")))
    };
    let (n, v) = (at(name)?, at(value)?);
    let mut names: Vec<&'r str> = Vec::with_capacity(rows.len());
    let mut values = Vec::with_capacity(rows.len());
    for (k, raw) in rows.iter().enumerate() {
        if raw.len() != columns.len() {
            return Err(Error::InvalidArgument(format!(
                "raw row {} has {} values for {} columns",
                k + 1,
                raw.len(),
                columns.len()
            )));
        }
        let key = raw[n].ok_or_else(|| {
            Error::InvalidValue(format!("pivot: NULL in the name column {name:?}"))
        })?;
        if names.contains(&key) {
            return Err(Error::InvalidValue(format!("pivot: name {key:?} twice")));
        }
        names.push(key);
        values.push(raw[v]);
    }
    Ok((names, vec![values]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Specs, Version};

    /// A bundle with one engine and one query whose variants overlap and whose transform uses every rule the
    /// real specs do not (yet) use.
    fn specs() -> Specs {
        Specs::from_bytes(
            br#"{"format_version": 3, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [{"open": "`", "close": "`", "escape": ["double"]}],
                                    "preferred_quote": "`",
                                    "word_pattern": "[a-z_]+"},
                    "strings": [{"kind": "string", "open": "'", "close": "'", "escape": ["double"]}],
                    "comments": [{"kind": "line", "open": "--"}],
                    "numbers": [{"pattern": "[0-9]+", "kind": "integer"}],
                    "statements": {"terminator": ";"}}},
                "queries": {"q": {"title": "Q",
                    "parameters": [{"name": "t", "type": "string"}, {"name": "n", "type": "integer"}],
                    "result": {"columns": [
                        {"name": "a", "type": "boolean", "nullable": false},
                        {"name": "b", "type": "string", "nullable": true},
                        {"name": "c", "type": "integer", "nullable": false},
                        {"name": "d", "type": "integer", "nullable": false}]},
                    "variants": [
                        {"engine": "e", "file": "old.sql", "sql": "SELECT 1"},
                        {"engine": "e", "since": "2", "file": "new.sql", "sql": "SHOW {{t}} :n -- :x\n:n",
                         "inline_parameters": {"t": "identifier"},
                         "transform": {"a": {"column": "Flags", "contains": "auto"},
                                       "b": {"column": "Def", "empty_as_null": true},
                                       "c": {"param": "n"}, "d": {"row_number": true}}}]}}}"#,
        )
        .unwrap()
    }

    #[test]
    fn the_last_matching_variant_wins() {
        let specs = specs();
        let old = specs.profile("e", Version::new(1, 0, 0)).unwrap();
        assert_eq!(old.query("q").unwrap().sql(), "SELECT 1");
        let new = specs.profile("e", Version::new(3, 0, 0)).unwrap();
        assert!(new.query("q").unwrap().has_transform());
        assert!(matches!(new.query("nope"), Err(Error::NotFound(_))));
        let early = specs.profile("e", Version::new(0, 1, 0)).unwrap();
        assert_eq!(early.query("q").unwrap().sql(), "SELECT 1");
    }

    #[test]
    fn render_and_bind() {
        let specs = specs();
        let q = specs
            .profile("e", Version::new(2, 0, 0))
            .unwrap()
            .query("q")
            .unwrap();
        let r = q.render(&[("t", "x`y"), ("n", "5")]).unwrap();
        assert_eq!(r.sql, "SHOW `x``y` :n -- :x\n:n");
        assert_eq!(r.placeholders.len(), 2);
        assert_eq!(
            q.render(&[("t", "x"), ("n", "z")]).unwrap_err().status(),
            crate::DbspecStatus::InvalidValue
        );
        assert!(matches!(
            q.render(&[("n", "1")]),
            Err(Error::InvalidValue(_))
        ));
        let bind = |style| r.bind(&style);
        assert_eq!(
            bind(PlaceholderStyle::Positional("?".into())),
            (
                "SHOW `x``y` ? -- :x\n?".to_owned(),
                vec!["n".to_owned(), "n".to_owned()]
            )
        );
        assert_eq!(
            bind(PlaceholderStyle::Numbered("$".into())),
            ("SHOW `x``y` $1 -- :x\n$1".to_owned(), vec!["n".to_owned()])
        );
        assert_eq!(
            bind(PlaceholderStyle::Named("@".into())),
            ("SHOW `x``y` @n -- :x\n@n".to_owned(), vec!["n".to_owned()])
        );
    }

    /// `pivot` folds name / value rows into one raw row; `null_if` turns a value into NULL first.
    #[test]
    fn pivot_and_null_if() {
        let specs = Specs::from_bytes(
            br#"{"format_version": 8, "engines": {"e": {"name": "E"}},
                "queries": {"q": {"title": "Q",
                    "result": {"columns": [
                        {"name": "size", "type": "integer", "nullable": true},
                        {"name": "kind", "type": "string", "nullable": true}]},
                    "variants": [{"engine": "e", "sql": "SHOW STATUS", "pivot": {"name": "N", "value": "V"},
                        "transform": {"size": {"column": "bytes", "null_if": "-1"},
                                      "kind": {"column": "type"}},
                        "extra_columns": [{"name": "x", "column": "other"}]}]}}}"#,
        )
        .unwrap();
        let q = specs
            .profile("e", Version::new(1, 0, 0))
            .unwrap()
            .query("q")
            .unwrap();
        let cols = ["N", "V"];
        let rows = q
            .transform(
                &[],
                &cols,
                &[
                    vec![Some("bytes"), Some("42")],
                    vec![Some("type"), Some("rt")],
                ],
            )
            .unwrap();
        use Cell::*;
        assert_eq!(rows, [vec![Integer(42), Text("rt".into()), Null]]);
        let rows = q
            .transform(&[], &cols, &[vec![Some("bytes"), Some("-1")]])
            .unwrap();
        assert_eq!(rows, [vec![Null, Null, Null]]);
        assert!(q.transform(&[], &cols, &[]).unwrap().is_empty());
        let twice = [vec![Some("type"), Some("a")], vec![Some("type"), Some("b")]];
        assert!(matches!(
            q.transform(&[], &cols, &twice),
            Err(Error::InvalidValue(_))
        ));
        let null_name = [vec![None, Some("a")]];
        assert!(matches!(
            q.transform(&[], &cols, &null_name),
            Err(Error::InvalidValue(_))
        ));
        assert!(matches!(
            q.transform(&[], &["N"], &[vec![Some("type")]]),
            Err(Error::InvalidValue(_))
        ));
    }

    #[test]
    fn transform_rules() {
        let specs = specs();
        let q = specs
            .profile("e", Version::new(2, 0, 0))
            .unwrap()
            .query("q")
            .unwrap();
        let rows = q
            .transform(
                &[("n", "-4")],
                &["Flags", "Def"],
                &[
                    vec![Some("pk auto\u{2003}x"), Some("")],
                    vec![Some("autox"), None],
                    vec![None, Some("0")],
                ],
            )
            .unwrap();
        use Cell::*;
        assert_eq!(
            rows,
            [
                vec![Boolean(true), Null, Integer(-4), Integer(1)],
                vec![Boolean(false), Null, Integer(-4), Integer(2)],
                vec![Boolean(false), Text("0".into()), Integer(-4), Integer(3)],
            ]
        );
        assert!(matches!(
            q.transform(&[("n", "1")], &["Flags"], &[vec![None]]),
            Err(Error::InvalidValue(_))
        ));
        let plain = specs
            .profile("e", Version::new(1, 0, 0))
            .unwrap()
            .query("q")
            .unwrap();
        assert!(matches!(
            plain.transform(&[], &[], &[]),
            Err(Error::InvalidArgument(_))
        ));
    }
}
