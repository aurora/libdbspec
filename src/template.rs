//! Templates: the mustache subset of database-specs (README, "Queries and templates"), for variant SQL with
//! inline parameters and for operation templates.

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::lexical::Lexical;
use crate::version::Version;

/// How a template parameter (of an operation, or a query's inline parameter) is written into SQL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Identifier,
    /// Split at `.`, each part quoted.
    QualifiedIdentifier,
    StringLiteral,
    /// As given.
    Integer,
    /// As given.
    SqlFragment,
    /// Only for sections.
    Boolean,
}

impl Kind {
    pub(crate) fn parse(text: &str) -> Option<Kind> {
        Some(match text {
            "identifier" => Kind::Identifier,
            "qualified-identifier" => Kind::QualifiedIdentifier,
            "string-literal" => Kind::StringLiteral,
            "integer" => Kind::Integer,
            "sql-fragment" => Kind::SqlFragment,
            "boolean" => Kind::Boolean,
            _ => return None,
        })
    }

    /// The name in the bundle.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Identifier => "identifier",
            Kind::QualifiedIdentifier => "qualified-identifier",
            Kind::StringLiteral => "string-literal",
            Kind::Integer => "integer",
            Kind::SqlFragment => "sql-fragment",
            Kind::Boolean => "boolean",
        }
    }

    /// The value as SQL text for this kind.
    pub(crate) fn quote(
        self,
        lexical: &Lexical,
        value: &str,
        version: Version,
        settings: &BTreeMap<String, String>,
    ) -> Result<String> {
        match self {
            Kind::Identifier => lexical.quote_identifier(value, version, settings),
            Kind::QualifiedIdentifier => Ok(value
                .split('.')
                .map(|part| lexical.quote_identifier(part, version, settings))
                .collect::<Result<Vec<_>>>()?
                .join(".")),
            Kind::StringLiteral => lexical.quote_string(value, version, settings),
            Kind::Integer | Kind::SqlFragment | Kind::Boolean => Ok(value.to_owned()),
        }
    }
}

/// A template value after quoting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Text(String),
    Bool(bool),
}

impl Value {
    /// Set: not empty, not false (an absent value is not set either).
    fn is_set(&self) -> bool {
        match self {
            Value::Text(t) => !t.is_empty(),
            Value::Bool(b) => *b,
        }
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `{{name` + `}}` at the start of `rest`: the name.
fn tag_name(rest: &str) -> Option<&str> {
    let end = rest.find("}}")?;
    let name = &rest[..end];
    (!name.is_empty() && name.chars().all(is_name_char)).then_some(name)
}

/// Renders `template`: sections first (`{{#name}}...{{/name}}` if set, `{{^name}}...{{/name}}` if not, the
/// nearest closing tag, no nesting), then `{{name}}`, which must have a value.
pub(crate) fn render(template: &str, values: &BTreeMap<String, Value>) -> Result<String> {
    let is_set = |name: &str| values.get(name).is_some_and(Value::is_set);
    // Sections, left to right; an opening tag without its closing tag stays text.
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find("{{") {
        let after = &rest[at + 2..];
        let section = after
            .strip_prefix(['#', '^'])
            .and_then(|tail| tag_name(tail).map(|name| (after.starts_with('#'), name)));
        if let Some((positive, name)) = section {
            let body_start = at + 2 + 1 + name.len() + 2;
            let close = format!("{{{{/{name}}}}}");
            if let Some(len) = rest[body_start..].find(&close) {
                out.push_str(&rest[..at]);
                if is_set(name) == positive {
                    out.push_str(&rest[body_start..body_start + len]);
                }
                rest = &rest[body_start + len + close.len()..];
                continue;
            }
        }
        out.push_str(&rest[..at + 2]);
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    // Variables.
    let mut rendered = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find("{{") {
        match tag_name(&rest[at + 2..]) {
            Some(name) => {
                rendered.push_str(&rest[..at]);
                match values.get(name) {
                    Some(Value::Text(t)) => rendered.push_str(t),
                    Some(Value::Bool(_)) => {
                        return Err(Error::InvalidValue(format!(
                            "template parameter {name}: a boolean is only for sections"
                        )));
                    }
                    None => {
                        return Err(Error::InvalidValue(format!(
                            "template parameter missing: {name}"
                        )));
                    }
                }
                rest = &rest[at + 2 + name.len() + 2..];
            }
            None => {
                rendered.push_str(&rest[..at + 2]);
                rest = &rest[at + 2..];
            }
        }
    }
    rendered.push_str(rest);
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    #[test]
    fn sections_and_variables() {
        let v = values(&[
            ("t", Value::Text("`t`".into())),
            ("cascade", Value::Bool(true)),
            ("empty", Value::Text(String::new())),
        ]);
        assert_eq!(
            render(
                "DROP TABLE {{t}}{{#cascade}} CASCADE{{/cascade}}{{^cascade}} RESTRICT{{/cascade}}",
                &v
            )
            .unwrap(),
            "DROP TABLE `t` CASCADE"
        );
        assert_eq!(
            render("{{#empty}}x{{/empty}}{{^empty}}y{{/empty}}", &v).unwrap(),
            "y"
        );
        assert_eq!(render("{{#absent}}x{{/absent}}z", &v).unwrap(), "z");
    }

    #[test]
    fn unclosed_section_and_braces_stay_text() {
        let v = values(&[("a", Value::Text("1".into()))]);
        assert_eq!(render("{{#a}}x {{a}}", &v).unwrap(), "{{#a}}x 1");
        assert_eq!(render("{ {{ }} {{a}}", &v).unwrap(), "{ {{ }} 1");
    }

    #[test]
    fn missing_value_fails() {
        let err = render("SELECT {{x}}", &BTreeMap::new()).unwrap_err();
        assert!(matches!(err, Error::InvalidValue(_)), "{err}");
    }
}
