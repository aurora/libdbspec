//! Calls with their own syntax, such as `TRIM(LEADING 'x' FROM s)`: which parameters and keywords may come next
//! (database-specs README, "Functions", "Forms"; reference: `tooling/dbspecs/forms.py`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::version::Range;

/// What fits a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParamSlot {
    Expression,
    Type,
    /// One of the parameter's values.
    Keyword,
    /// A new name.
    Name,
    /// Expressions with commas between them.
    List,
    Unknown,
}

impl ParamSlot {
    pub fn as_str(self) -> &'static str {
        match self {
            ParamSlot::Expression => "expression",
            ParamSlot::Type => "type",
            ParamSlot::Keyword => "keyword",
            ParamSlot::Name => "name",
            ParamSlot::List => "list",
            ParamSlot::Unknown => "unknown",
        }
    }

    fn parse(text: &str, field: &str) -> Result<Self> {
        Ok(match text {
            "expression" => ParamSlot::Expression,
            "type" => ParamSlot::Type,
            "keyword" => ParamSlot::Keyword,
            "name" => ParamSlot::Name,
            "list" => ParamSlot::List,
            "unknown" => ParamSlot::Unknown,
            other => return Err(Error::Parse(format!("{field}: unknown slot {other:?}"))),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Parens {
    Required,
    None,
    Optional,
}

impl Parens {
    pub(crate) fn parse(text: &str, field: &str) -> Result<Self> {
        match text {
            "required" => Ok(Parens::Required),
            "none" => Ok(Parens::None),
            "optional" => Ok(Parens::Optional),
            other => Err(Error::Parse(format!("{field}: unknown parens {other:?}"))),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Part {
    Keyword(String),
    Punct(String),
    Param {
        name: String,
        slot: ParamSlot,
        values: Vec<String>,
    },
    Optional(Vec<Part>),
    Choice(Vec<Vec<Part>>),
    Group(Vec<Part>),
    Repeat(Box<Part>),
}

#[derive(Debug)]
pub(crate) struct Form {
    pub(crate) text: Box<str>,
    pub(crate) parens: Parens,
    pub(crate) parts: Vec<Part>,
    pub(crate) versions: Vec<Range>,
    pub(crate) notes: Vec<String>,
}

impl Part {
    pub(crate) fn parse_all(values: &[Value], field: &str) -> Result<Vec<Part>> {
        values.iter().map(|v| Part::parse(v, field)).collect()
    }

    fn parse(value: &Value, field: &str) -> Result<Part> {
        let bad = || Error::Parse(format!("{field}: unknown form part {value}"));
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let list = |v: &Value| -> Result<Vec<Part>> {
            Part::parse_all(v.as_array().ok_or_else(bad)?, field)
        };
        if let Some(word) = text("keyword") {
            Ok(Part::Keyword(word))
        } else if let Some(punct) = text("punct") {
            Ok(Part::Punct(punct))
        } else if let Some(name) = text("param") {
            let values = value.get("values").and_then(Value::as_array);
            Ok(Part::Param {
                name,
                slot: ParamSlot::parse(&text("slot").ok_or_else(bad)?, field)?,
                values: values
                    .into_iter()
                    .flatten()
                    .map(|v| v.as_str().map(str::to_owned).ok_or_else(bad))
                    .collect::<Result<_>>()?,
            })
        } else if let Some(parts) = value.get("optional") {
            Ok(Part::Optional(list(parts)?))
        } else if let Some(parts) = value.get("group") {
            Ok(Part::Group(list(parts)?))
        } else if let Some(alternatives) = value.get("choice").and_then(Value::as_array) {
            Ok(Part::Choice(
                alternatives.iter().map(list).collect::<Result<_>>()?,
            ))
        } else if let Some(part) = value.get("repeat") {
            Ok(Part::Repeat(Box::new(Part::parse(part, field)?)))
        } else {
            Err(bad())
        }
    }

    /// Every part, depth first.
    pub(crate) fn walk<'a>(parts: &'a [Part], visit: &mut dyn FnMut(&'a Part)) {
        for p in parts {
            visit(p);
            match p {
                Part::Optional(inner) | Part::Group(inner) => Part::walk(inner, visit),
                Part::Choice(alternatives) => {
                    for a in alternatives {
                        Part::walk(a, visit);
                    }
                }
                Part::Repeat(inner) => Part::walk(std::slice::from_ref(inner), visit),
                _ => {}
            }
        }
    }
}

type Words<'a> = HashSet<&'a str>;

/// The keywords a sequence can start with, and whether it can be empty.
fn first_of_all(parts: &[Part]) -> (Words<'_>, bool) {
    let mut out = HashSet::new();
    for p in parts {
        let (first, empty) = first(p);
        out.extend(first);
        if !empty {
            return (out, false);
        }
    }
    (out, true)
}

fn first(part: &Part) -> (Words<'_>, bool) {
    match part {
        Part::Keyword(w) => (HashSet::from([w.as_str()]), false),
        Part::Optional(inner) => (first_of_all(inner).0, true),
        Part::Choice(alternatives) => {
            let mut out = HashSet::new();
            let mut empty = false;
            for a in alternatives {
                let (first, e) = first_of_all(a);
                out.extend(first);
                empty |= e;
            }
            (out, empty)
        }
        Part::Repeat(inner) => first(inner),
        _ => (HashSet::new(), false),
    }
}

/// The keywords that may come right after each parameter (by address).
fn follow_sets<'a>(
    parts: &'a [Part],
    follow: &Words<'a>,
    out: &mut HashMap<*const Part, Words<'a>>,
) {
    for (i, p) in parts.iter().enumerate() {
        let (mut next, empty) = first_of_all(&parts[i + 1..]);
        if empty {
            next.extend(follow);
        }
        match p {
            Part::Param { .. } => {
                out.insert(p, next);
            }
            Part::Optional(inner) => follow_sets(inner, &next, out),
            Part::Choice(alternatives) => {
                for a in alternatives {
                    follow_sets(a, &next, out);
                }
            }
            Part::Repeat(inner) => {
                next.extend(first(inner).0);
                follow_sets(std::slice::from_ref(inner), &next, out);
            }
            _ => {}
        }
    }
}

/// An argument token of a call as the forms see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    /// Upper case.
    Word(String),
    Punct(String),
    /// A parenthesised group.
    Group,
    Other,
}

/// What may come at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Candidate<'a> {
    /// The parameter begins here (`start`) or goes on.
    Param {
        part: &'a Part,
        start: bool,
    },
    Keyword(&'a str),
}

impl PartialEq for Part {
    /// The same part, not an equal one: candidates are told apart by the parameter's name.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Part::Param { name: a, .. }, Part::Param { name: b, .. }) => a == b,
            _ => std::ptr::eq(self, other),
        }
    }
}

impl Eq for Part {}

struct Matcher<'a, 'u> {
    units: &'u [Unit],
    follows: HashMap<*const Part, Words<'a>>,
    every: Words<'a>,
    also_stop: &'u HashSet<&'a str>,
    /// Keywords of a form that are also values in an expression.
    values: &'u [&'u str],
    out: RefCell<Vec<Candidate<'a>>>,
}

impl<'a> Matcher<'a, '_> {
    fn note(&self, c: Candidate<'a>) {
        let mut out = self.out.borrow_mut();
        if !out.contains(&c) {
            out.push(c);
        }
    }

    /// Calls `next` with every index the parts can reach from `k`.
    fn all(&self, parts: &'a [Part], k: usize, next: &mut dyn FnMut(usize)) {
        match parts.split_first() {
            None => next(k),
            Some((p, rest)) => self.one(p, k, &mut |k2| self.all(rest, k2, next)),
        }
    }

    fn one(&self, part: &'a Part, k: usize, next: &mut dyn FnMut(usize)) {
        let unit = self.units.get(k);
        match part {
            Part::Keyword(w) => match unit {
                None => self.note(Candidate::Keyword(w)),
                Some(Unit::Word(u)) if u == w => next(k + 1),
                _ => {}
            },
            Part::Punct(p) => {
                if matches!(unit, Some(Unit::Punct(u)) if u == p) {
                    next(k + 1);
                }
            }
            Part::Group(_) => {
                if unit == Some(&Unit::Group) {
                    next(k + 1);
                }
            }
            Part::Param { slot, values, .. } => self.param(part, *slot, values, k, next),
            Part::Optional(inner) => {
                self.all(inner, k, next);
                next(k);
            }
            Part::Choice(alternatives) => {
                for a in alternatives {
                    self.all(a, k, next);
                }
            }
            Part::Repeat(inner) => self.repeat(inner, k, &mut HashSet::new(), next),
        }
    }

    fn repeat(
        &self,
        part: &'a Part,
        k: usize,
        seen: &mut HashSet<usize>,
        next: &mut dyn FnMut(usize),
    ) {
        self.one(part, k, &mut |k2| {
            if seen.insert(k2) {
                next(k2);
                if k2 > k {
                    self.repeat(part, k2, seen, next);
                }
            }
        });
    }

    fn param(
        &self,
        part: &'a Part,
        slot: ParamSlot,
        values: &[String],
        k: usize,
        next: &mut dyn FnMut(usize),
    ) {
        let n = self.units.len();
        if k == n {
            self.note(Candidate::Param { part, start: true });
            return;
        }
        if slot == ParamSlot::Keyword {
            if let Unit::Word(w) = &self.units[k]
                && (values.is_empty() || values.iter().any(|v| v.to_uppercase() == *w))
            {
                next(k + 1);
            }
            return;
        }
        // An expression ends at any keyword of the form; a list or opaque text only at one that may follow it.
        let loose = matches!(slot, ParamSlot::List | ParamSlot::Unknown);
        let own = if loose {
            self.follows.get(&std::ptr::from_ref(part))
        } else {
            Some(&self.every)
        };
        let stops = |w: &str| {
            (own.is_some_and(|o| o.contains(w)) || self.also_stop.contains(w))
                && !self.values.contains(&w)
        };
        for m in k + 1..=n {
            match &self.units[m - 1] {
                Unit::Word(w) if stops(w) => return,
                Unit::Punct(p) if p == "," && !loose => return,
                _ => {}
            }
            if m == n {
                self.note(Candidate::Param { part, start: false });
            }
            next(m);
        }
    }
}

impl Form {
    pub(crate) fn keywords(&self) -> Words<'_> {
        let mut out = HashSet::new();
        Part::walk(&self.parts, &mut |p| {
            if let Part::Keyword(w) = p {
                out.insert(w.as_str());
            }
        });
        out
    }

    /// What may come after `units`, the call's arguments before the cursor; empty when they do not fit the form.
    /// `also_stop`: keywords of the function's other forms; `values`: keywords that are values in an expression.
    pub(crate) fn candidates<'a>(
        &'a self,
        units: &[Unit],
        also_stop: &HashSet<&'a str>,
        values: &[&str],
    ) -> Vec<Candidate<'a>> {
        let mut follows = HashMap::new();
        follow_sets(&self.parts, &HashSet::new(), &mut follows);
        let matcher = Matcher {
            units,
            follows,
            every: self.keywords(),
            also_stop,
            values,
            out: RefCell::new(Vec::new()),
        };
        matcher.all(&self.parts, 0, &mut |_| {});
        matcher.out.into_inner()
    }
}
