//! Completion at a cursor, level 1 (ADR-0004; database-specs README, "Completion"; reference:
//! `tooling/dbspecs/completion.py`, `dbspecs show complete`): the slots that fit at an offset, the relations in scope,
//! the text a choice replaces and the call the cursor is in. The client fills the slots with names from its schema.
//! Where the rules cannot decide, the answer is the slot `unknown`.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::catalog::Signature;
use crate::error::{Error, Result};
use crate::forms::{Candidate, ParamSlot, Parens, Part, Unit as FormUnit};
use crate::highlight::{TokenClass, classify};
use crate::lexer::{TokenKind, unit_at};
use crate::profile::Profile;

/// The reference's fixed word lists. They are SQL that database-specs keeps in its tooling, not in the bundle; when
/// the bundle has them, they are read from there and this module goes.
mod words {
    /// Words glued to `(` that are no calls.
    pub(super) const NOT_CALLS: &[&str] = &[
        "EXISTS",
        "IN",
        "ANY",
        "SOME",
        "ALL",
        "OVER",
        "FILTER",
        "WITHIN",
        "VALUES",
        "USING",
        "AS",
        "ON",
        "KEY",
        "INDEX",
        "UNIQUE",
        "CHECK",
        "PRIMARY",
        "REFERENCES",
        "LATERAL",
        "ROW",
        "ARRAY",
        "TABLE",
        "INTO",
        "WITH",
    ];
    /// Words that separate the arguments of a call with its own syntax.
    pub(super) const ARGUMENT_SEPARATORS: &[&str] =
        &["FROM", "FOR", "IN", "USING", "AS", "PLACING"];
    pub(super) const SUBQUERY_STARTS: &[&str] = &["SELECT", "WITH", "VALUES"];
    /// `CREATE FUNCTION f(`: a parameter list.
    pub(super) const ROUTINES: &[&str] = &["FUNCTION", "PROCEDURE"];
    /// `INSERT INTO t(`, `REFERENCES t(`: a column list, no call.
    pub(super) const COLUMN_LIST_AFTER: &[&str] = &["INTO", "REFERENCES", "TABLE"];
    /// The same, with the index's `ON t (`.
    pub(super) const COLUMNS_OF: &[&str] = &["INTO", "ON", "REFERENCES"];
    pub(super) const SELECT: &str = "SELECT";
    pub(super) const SELECT_MODIFIERS: &[&[&str]] = &[
        &["DISTINCT"],
        &["ALL"],
        &["TOP", "$number"],
        &["SQL_CALC_FOUND_ROWS"],
        &["DISTINCTROW"],
    ];
    /// Words that end a select list (besides the dialect's set operators).
    pub(super) const SELECT_LIST_ENDS: &[&str] = &[
        "FROM", "WHERE", "GROUP", "ORDER", "LIMIT", "HAVING", "INTO", "WINDOW", "FOR", "OFFSET",
        "FETCH", "OPTION",
    ];
    pub(super) const WITH: &str = "WITH";
    pub(super) const RECURSIVE: &str = "RECURSIVE";
    pub(super) const CTE_OPTIONS: &[&[&str]] = &[&["MATERIALIZED"], &["NOT", "MATERIALIZED"]];
    /// A parenthesis after one of these (or a comma) is a derived table.
    pub(super) const DERIVED_AFTER: &[&str] = &["FROM", "JOIN", "APPLY"];
    pub(super) const INTO: &str = "INTO";
    /// `CONVERT(x USING |`: a character set, which no slot describes.
    pub(super) const USING: &str = "USING";
    /// Keywords of a form that are also values in an expression.
    pub(super) const VALUES: &[&str] = &["NULL", "TRUE", "FALSE", "UNKNOWN", "NOT"];
    pub(super) const DEFAULT_ALIAS: &str = "AS";
    pub(super) const DEFAULT_LATERAL: &str = "LATERAL";
    /// Tried first as the type spelling that tells whether the cursor is at a type position.
    pub(super) const PLAIN_TYPES: &[&str] = &["INTEGER", "INT", "TEXT"];
}

/// What fits at a cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Column,
    Function,
    Keyword,
    Type,
    /// A table reference: a schema or a table.
    Relation,
    Table,
    Schema,
    /// The name of something the statement creates.
    NewName,
    NewAlias,
    /// The rules do not know the position.
    Unknown,
}

impl Slot {
    pub fn as_str(self) -> &'static str {
        match self {
            Slot::Column => "column",
            Slot::Function => "function",
            Slot::Keyword => "keyword",
            Slot::Type => "type",
            Slot::Relation => "relation",
            Slot::Table => "table",
            Slot::Schema => "schema",
            Slot::NewName => "new-name",
            Slot::NewAlias => "new-alias",
            Slot::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationKind {
    Table,
    Cte,
    /// A subquery in FROM.
    Derived,
    /// A table function.
    Function,
}

impl RelationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RelationKind::Table => "table",
            RelationKind::Cte => "cte",
            RelationKind::Derived => "derived",
            RelationKind::Function => "function",
        }
    }
}

/// A relation the statement brings into scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    /// As written, without quotes, qualified with dots; `None` for a derived table.
    pub name: Option<String>,
    pub alias: Option<String>,
    pub kind: RelationKind,
    /// Where the statement names them; else ask the schema.
    pub columns: Option<Vec<String>>,
}

/// A CTE of the statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cte {
    /// Lower case.
    pub name: String,
    pub columns: Option<Vec<String>>,
}

/// The name before a `.` at the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qualifier {
    pub text: String,
    /// Index in `Completion::relations` of the relation it names; `None`: a schema, or unknown.
    pub relation: Option<usize>,
}

/// A call around the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// As written.
    pub function: String,
    /// From 0; `None` after a keyword that separates arguments (`CAST(x AS |`).
    pub argument: Option<usize>,
}

/// A parameter that may begin or go on at the cursor, of a call with its own syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallParameter<'s> {
    pub name: &'s str,
    pub slot: ParamSlot,
    /// The words a keyword parameter takes.
    pub values: &'s [String],
}

/// The innermost call around the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSignature<'s> {
    pub call: Call,
    /// The function's signatures; `None`: it is not in the function list, or internal.
    pub signatures: Option<Vec<&'s Signature>>,
    pub params: Vec<CallParameter<'s>>,
    /// The enclosing calls, from the inside out.
    pub outer: Vec<Call>,
}

/// The answer for a cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion<'s> {
    /// What fits; empty: nothing to complete (inside a string, comment, number or variable).
    pub slots: Vec<Slot>,
    pub qualifier: Option<Qualifier>,
    /// The relations in scope.
    pub relations: Vec<Relation>,
    /// Every CTE of the statement: candidates for a relation.
    pub ctes: Vec<Cte>,
    /// The bytes a choice replaces: the word or quoted name at the cursor, else empty at the cursor.
    pub replace: (usize, usize),
    pub signature: Option<CallSignature<'s>>,
}

// --- the bundle's data ---

#[derive(Debug, Deserialize)]
pub(crate) struct ClauseDoc {
    open: Vec<Vec<String>>,
    slot: String,
    #[serde(default)]
    list: bool,
    alias: Option<bool>,
    #[serde(default)]
    unless_after: Vec<String>,
    #[serde(default, rename = "in")]
    within: Vec<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CompletionDoc {
    alias: Option<String>,
    lateral: Option<String>,
    #[serde(default)]
    clauses: Vec<ClauseDoc>,
    #[serde(default)]
    skip: Vec<Vec<String>>,
    #[serde(default)]
    stop: Vec<String>,
    #[serde(default)]
    set_operators: Vec<String>,
    #[serde(default)]
    not_alias: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClauseSlot {
    Relation,
    Expression,
    Column,
    NewName,
}

#[derive(Debug)]
struct Clause {
    slot: ClauseSlot,
    list: bool,
    alias: bool,
    unless_after: Vec<String>,
    within: Vec<Vec<String>>,
}

#[derive(Debug)]
pub(crate) struct CompletionRules {
    clauses: Vec<Clause>,
    /// Openers and the index of their clause, the longest first.
    openers: Vec<(Vec<String>, usize)>,
    alias: String,
    lateral: String,
    skip: Vec<Vec<String>>,
    stop: Vec<String>,
    set_operators: Vec<String>,
    not_alias: Vec<String>,
    qualifier: String,
}

fn upper(words: Vec<String>) -> Vec<String> {
    words.into_iter().map(|w| w.to_uppercase()).collect()
}

impl CompletionRules {
    pub(crate) fn from_doc(
        dialect: &str,
        doc: CompletionDoc,
        qualifier: Option<&str>,
        name_skip: &[Vec<String>],
    ) -> Result<Self> {
        let mut clauses = Vec::new();
        let mut openers = Vec::new();
        for c in doc.clauses {
            let slot = match c.slot.as_str() {
                "relation" => ClauseSlot::Relation,
                "expression" => ClauseSlot::Expression,
                "column" => ClauseSlot::Column,
                "new-name" => ClauseSlot::NewName,
                other => {
                    return Err(Error::Parse(format!(
                        "context.{dialect}.completion.clauses: unknown slot {other:?}"
                    )));
                }
            };
            if c.open.iter().any(Vec::is_empty) {
                return Err(Error::Parse(format!(
                    "context.{dialect}.completion.clauses: empty opener"
                )));
            }
            openers.extend(c.open.into_iter().map(|o| (o, clauses.len())));
            clauses.push(Clause {
                slot,
                list: c.list,
                alias: c.alias.unwrap_or(true),
                unless_after: upper(c.unless_after),
                within: c.within,
            });
        }
        openers.sort_by_key(|(o, _)| std::cmp::Reverse(o.len()));
        let word = |w: Option<String>, default: &str| {
            w.map_or_else(|| default.to_owned(), |w| w.to_uppercase())
        };
        Ok(CompletionRules {
            clauses,
            openers,
            alias: word(doc.alias, words::DEFAULT_ALIAS),
            lateral: word(doc.lateral, words::DEFAULT_LATERAL),
            skip: doc
                .skip
                .into_iter()
                .chain(name_skip.iter().cloned())
                .collect(),
            stop: upper(doc.stop),
            set_operators: upper(doc.set_operators),
            not_alias: upper(doc.not_alias),
            qualifier: qualifier.unwrap_or(".").to_owned(),
        })
    }
}

// --- the statement around the cursor ---

const EXPRESSION: [Slot; 3] = [Slot::Column, Slot::Function, Slot::Keyword];

#[derive(Clone, Debug)]
struct Tok<'a> {
    text: &'a str,
    /// A word in upper case; empty for anything else.
    up: String,
    kind: TokenKind,
    class: TokenClass,
    start: usize,
    end: usize,
    unterminated: bool,
}

impl Tok<'_> {
    fn punct(&self, text: &str) -> bool {
        matches!(self.kind, TokenKind::Punctuation | TokenKind::Operator) && self.text == text
    }

    fn is(&self, word: &str) -> bool {
        !self.up.is_empty() && self.up == word
    }

    fn is_in<S: AsRef<str>>(&self, words: &[S]) -> bool {
        !self.up.is_empty() && words.iter().any(|w| w.as_ref() == self.up)
    }

    fn is_name(&self) -> bool {
        matches!(self.kind, TokenKind::Word | TokenKind::Identifier)
    }

    /// The name without its quotes.
    fn name(&self) -> String {
        let mut chars = self.text.chars();
        if self.kind == TokenKind::Identifier && self.text.chars().nth(1).is_some() {
            chars.next();
            chars.next_back();
        }
        chars.as_str().to_owned()
    }

    fn comment(&self) -> bool {
        matches!(
            self.class,
            TokenClass::CommentLine
                | TokenClass::CommentBlock
                | TokenClass::CommentHint
                | TokenClass::CommentExecutable
        )
    }

    fn keyword(&self) -> bool {
        matches!(
            self.class,
            TokenClass::KeywordReserved | TokenClass::KeywordNonreserved
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reference {
    relation: Relation,
    /// A derived table's parentheses.
    span: Option<(usize, usize)>,
}

/// The tokens of a statement (no comments) with their parenthesis depths.
struct Statement<'a, 'r> {
    toks: Vec<Tok<'a>>,
    depths: Vec<i64>,
    rules: &'r CompletionRules,
}

impl<'a, 'r> Statement<'a, 'r> {
    fn new(all: &[Tok<'a>], rules: &'r CompletionRules) -> Self {
        let toks: Vec<Tok<'a>> = all.iter().filter(|t| !t.comment()).cloned().collect();
        let mut depth = 0;
        let depths = toks
            .iter()
            .map(|t| {
                if t.punct(")") {
                    depth -= 1;
                }
                let at = depth;
                if t.punct("(") {
                    depth += 1;
                }
                at
            })
            .collect();
        Statement {
            toks,
            depths,
            rules,
        }
    }

    fn len(&self) -> usize {
        self.toks.len()
    }

    fn level_at(&self, i: usize) -> i64 {
        self.depths.get(i).copied().unwrap_or(0)
    }

    fn dot(&self, i: usize) -> bool {
        self.toks
            .get(i)
            .is_some_and(|t| t.text == self.rules.qualifier)
    }

    fn name_at(&self, i: usize) -> bool {
        self.toks.get(i).is_some_and(Tok::is_name)
    }

    /// The end if the sequence matches at `i`: words, literal tokens, `$name`, `$number`.
    fn matches<S: AsRef<str>>(&self, mut i: usize, seq: &[S]) -> Option<usize> {
        for w in seq {
            let w = w.as_ref();
            let t = self.toks.get(i)?;
            if w == "$name" {
                if !t.is_name() {
                    return None;
                }
                i += 1;
                while self.dot(i) && self.name_at(i + 1) {
                    i += 2;
                }
                continue;
            }
            if w == "$number" {
                let number = |k: usize| {
                    self.toks
                        .get(k)
                        .is_some_and(|t| t.kind == TokenKind::Number)
                };
                if number(i) {
                    i += 1;
                } else if t.punct("(")
                    && number(i + 1)
                    && self.toks.get(i + 2).is_some_and(|t| t.punct(")"))
                {
                    i += 3;
                } else {
                    return None;
                }
                continue;
            }
            let fits = if t.kind == TokenKind::Word {
                t.up == w.to_uppercase()
            } else {
                t.text == w
            };
            if !fits {
                return None;
            }
            i += 1;
        }
        Some(i)
    }

    fn skip<S: AsRef<str>, Q: AsRef<[S]>>(&self, mut i: usize, seqs: &[Q]) -> usize {
        while let Some(j) = seqs
            .iter()
            .find_map(|s| self.matches(i, s.as_ref()).filter(|&j| j > i))
        {
            i = j;
        }
        i
    }

    /// The index of the `)` that closes the `(` at `i`, or the number of tokens.
    fn close(&self, i: usize) -> usize {
        (i + 1..self.len())
            .find(|&j| self.toks[j].punct(")") && self.depths[j] == self.depths[i])
            .unwrap_or(self.len())
    }

    /// The first token inside the innermost `(` at depth `level - 1` before `i`.
    fn level_start(&self, i: usize, level: i64) -> usize {
        if level == 0 {
            return 0;
        }
        (0..i)
            .rev()
            .find(|&k| self.toks[k].punct("(") && self.depths[k] == level - 1)
            .map_or(0, |k| k + 1)
    }

    fn level_end(&self, i: usize, level: i64) -> usize {
        if level == 0 {
            return self.len();
        }
        (i..self.len())
            .find(|&k| self.toks[k].punct(")") && self.depths[k] == level - 1)
            .unwrap_or(self.len())
    }

    /// The `(` that opens the level starting at `lo`.
    fn opener_of(&self, lo: usize) -> Option<usize> {
        lo.checked_sub(1).filter(|&k| self.toks[k].punct("("))
    }

    /// The `(` at `k` belongs to a call: a word glued to it that is no keyword construct and starts no subquery.
    fn is_call(&self, k: usize) -> bool {
        let Some(name) = k.checked_sub(1).map(|n| &self.toks[n]) else {
            return false;
        };
        if name.kind != TokenKind::Word
            || name.end != self.toks[k].start
            || name.is_in(words::NOT_CALLS)
            || name.class == TokenClass::Type
            || self
                .toks
                .get(k + 1)
                .is_some_and(|t| t.is_in(words::SUBQUERY_STARTS))
            || (k >= 2 && self.toks[k - 2].is_in(words::ROUTINES))
        {
            return false;
        }
        let mut j = k - 1;
        while j >= 2 && self.toks[j - 1].text == "." {
            j -= 2;
        }
        !(j >= 1 && self.toks[j - 1].is_in(words::COLUMN_LIST_AFTER))
    }

    /// The names of a select list's items, or `None` when one has no name of its own.
    fn select_columns(&self, start: usize, end: usize) -> Option<Vec<String>> {
        let level = self.level_at(start);
        let select = (start..end)
            .find(|&i| self.toks[i].is(words::SELECT))
            .unwrap_or(end);
        let mut i = self.skip(select + 1, words::SELECT_MODIFIERS);
        let mut columns = Vec::new();
        let mut item_start = i;
        while i <= end {
            let t = (i < end).then(|| &self.toks[i]);
            let comma = t.is_some_and(|t| t.punct(","));
            let ends = t.is_none_or(|t| {
                self.depths[i] == level
                    && (comma
                        || t.is_in(words::SELECT_LIST_ENDS)
                        || t.is_in(&self.rules.set_operators))
            });
            if ends {
                columns.push(self.item_name(&self.toks[item_start..i])?);
                item_start = i + 1;
                if !comma {
                    break;
                }
            }
            i += 1;
        }
        (!columns.is_empty()).then_some(columns)
    }

    fn item_name(&self, item: &[Tok<'_>]) -> Option<String> {
        if item.iter().any(|t| t.punct("*")) {
            return None;
        }
        let (last, before) = item.split_last()?;
        if !last.is_name() || last.class == TokenClass::KeywordReserved {
            return None;
        }
        let named = before.last().is_none_or(|b| {
            b.is(&self.rules.alias)
                || b.text == self.rules.qualifier
                || b.punct(")")
                || matches!(
                    b.kind,
                    TokenKind::Identifier | TokenKind::Number | TokenKind::String
                )
                || (b.kind == TokenKind::Word
                    && matches!(
                        b.class,
                        TokenClass::Identifier | TokenClass::KeywordNonreserved
                    ))
        });
        named.then(|| last.name())
    }

    /// The names of a parenthesised column list at `j`.
    fn column_list(&self, j: usize, end: usize) -> Option<Vec<String>> {
        if j >= end || !self.toks[j].punct("(") {
            return None;
        }
        let names = &self.toks[j + 1..self.close(j)];
        Some(
            names
                .iter()
                .filter(|t| t.is_name())
                .map(Tok::name)
                .collect(),
        )
    }

    /// The part of a level between set operators that holds the token `at`.
    fn branch(&self, lo: usize, hi: usize, at: usize) -> (usize, usize) {
        let level = self.level_at(lo);
        let (mut from, mut to) = (lo, hi);
        for k in lo..hi {
            if self.depths[k] == level && self.toks[k].is_in(&self.rules.set_operators) {
                if k < at {
                    from = k + 1;
                } else if to == hi {
                    to = k;
                }
            }
        }
        (from, to)
    }

    fn opener_ok(&self, i: usize, clause: &Clause) -> bool {
        if i > 0 && self.toks[i - 1].is_in(&clause.unless_after) {
            return false;
        }
        if clause.within.is_empty() {
            return true;
        }
        let start = self.skip(0, &[[words::WITH, words::RECURSIVE]]);
        clause
            .within
            .iter()
            .any(|s| self.matches(0, s).is_some() || self.matches(start, s).is_some())
    }

    /// The clause opener at this level before `at` that ends last, and the index after it.
    fn choose_clause(&self, lo: usize, at: usize, level: i64) -> Option<(&'r Clause, usize)> {
        let mut best: Option<(&'r Clause, usize)> = None;
        for k in (lo..at).filter(|&k| self.depths[k] == level) {
            for (seq, c) in &self.rules.openers {
                let clause = &self.rules.clauses[*c];
                // Of the openers that end at the same token the one that starts first is the longest.
                if let Some(j) = self.matches(k, seq)
                    && j <= at
                    && best.is_none_or(|(_, b)| j > b)
                    && (k..j).all(|m| self.depths[m] == level)
                    && self.opener_ok(k, clause)
                {
                    best = Some((clause, j));
                }
            }
        }
        best
    }

    /// The longest opener that starts at `i`.
    fn clause_at(&self, i: usize, hi: usize) -> Option<(&'r Clause, usize)> {
        self.rules.openers.iter().find_map(|(seq, c)| {
            let clause = &self.rules.clauses[*c];
            let j = self.matches(i, seq).filter(|&j| j <= hi)?;
            self.opener_ok(i, clause).then_some((clause, j))
        })
    }

    /// The relations of one query level. A reference that contains the token being typed is left out, and that token
    /// is no alias.
    fn relations(
        &self,
        lo: usize,
        hi: usize,
        ctes: &[Cte],
        typing: Option<usize>,
    ) -> Vec<Reference> {
        let level = self.level_at(lo);
        let toks = &self.toks;
        let glued = |j: usize| j < hi && toks[j].punct("(") && toks[j].start == toks[j - 1].end;
        let mut out = Vec::new();
        let mut i = lo;
        while i < hi {
            let Some((clause, mut j)) = (self.depths[i] == level)
                .then(|| self.clause_at(i, hi))
                .flatten()
            else {
                i += 1;
                continue;
            };
            if clause.slot != ClauseSlot::Relation {
                i = j;
                continue;
            }
            while j < hi {
                j = self.skip(j, &self.rules.skip);
                if j >= hi {
                    break;
                }
                let mut reference;
                if toks[j].punct("(") {
                    let k = self.close(j);
                    let columns = toks
                        .get(j + 1)
                        .filter(|t| t.is_in(words::SUBQUERY_STARTS))
                        .and_then(|_| self.select_columns(j + 1, k));
                    reference = Reference {
                        relation: Relation {
                            name: None,
                            alias: None,
                            kind: RelationKind::Derived,
                            columns,
                        },
                        span: Some((j, k)),
                    };
                    j = k + 1;
                } else if toks[j].is_name()
                    && self.clause_at(j, hi).is_none()
                    && (toks[j].class != TokenClass::KeywordReserved
                        || (glued(j + 1)
                            && !toks[j].is_in(words::NOT_CALLS)
                            && !toks[j].is_in(words::SUBQUERY_STARTS)))
                {
                    let start = j;
                    let mut parts = vec![toks[j].name()];
                    j += 1;
                    while j + 1 < hi && self.dot(j) && self.name_at(j + 1) {
                        parts.push(toks[j + 1].name());
                        j += 2;
                    }
                    if j < hi && self.dot(j) {
                        break; // `schema.` being typed
                    }
                    let mut relation = Relation {
                        name: Some(parts.join(".")),
                        alias: None,
                        kind: RelationKind::Table,
                        columns: None,
                    };
                    if glued(j) {
                        relation.kind = RelationKind::Function;
                        j = self.close(j) + 1;
                    } else if let [name] = parts.as_slice()
                        && let Some(cte) = ctes.iter().find(|c| c.name == name.to_lowercase())
                    {
                        relation.kind = RelationKind::Cte;
                        relation.columns = cte.columns.clone();
                    }
                    reference = Reference {
                        relation,
                        span: None,
                    };
                    if typing.is_some_and(|t| start <= t && t < j) {
                        break;
                    }
                } else {
                    break;
                }
                if clause.alias {
                    let explicit = j < hi && toks[j].is(&self.rules.alias);
                    let a = j + usize::from(explicit);
                    if a < hi
                        && typing != Some(a)
                        && toks[a].is_name()
                        && !toks[a].is_in(&self.rules.not_alias)
                        && (explicit || toks[a].class != TokenClass::KeywordReserved)
                    {
                        reference.relation.alias = Some(toks[a].name());
                        j = a + 1;
                        if let Some(columns) = self.column_list(j, hi) {
                            reference.relation.columns = Some(columns);
                            j = self.close(j) + 1;
                        }
                    }
                }
                let relation = &reference.relation;
                let named = relation.alias.as_ref().is_some_and(|a| !a.is_empty());
                if relation.kind != RelationKind::Derived || named {
                    out.push(reference);
                }
                if !clause.list || j >= hi || !toks[j].punct(",") {
                    break;
                }
                j += 1;
            }
            i = j.max(i + 1);
        }
        out
    }

    fn ctes(&self) -> Vec<Cte> {
        let toks = &self.toks;
        let n = self.len();
        let mut out: Vec<Cte> = Vec::new();
        for i in (0..n).filter(|&i| toks[i].is(words::WITH)) {
            let mut j = i + 1;
            if j < n && toks[j].is(words::RECURSIVE) {
                j += 1;
            }
            while self.name_at(j) {
                let name = toks[j].name().to_lowercase();
                j += 1;
                let mut columns = self.column_list(j, n);
                if columns.is_some() {
                    j = self.close(j) + 1;
                }
                if j >= n || !toks[j].is(&self.rules.alias) {
                    break;
                }
                j = self.skip(j + 1, words::CTE_OPTIONS);
                if j < n && toks[j].punct("(") {
                    let k = self.close(j);
                    if columns.is_none() {
                        columns = self.select_columns(j + 1, k);
                    }
                    match out.iter_mut().find(|c| c.name == name) {
                        Some(cte) => cte.columns = columns,
                        None => out.push(Cte { name, columns }),
                    }
                    j = k + 1;
                }
                if j < n && toks[j].punct(",") {
                    j += 1;
                } else {
                    break;
                }
            }
        }
        out
    }

    /// The arguments of a call from `start` to `end` as forms match them.
    fn call_units(&self, start: usize, end: usize) -> Vec<FormUnit> {
        let mut out = Vec::new();
        let mut k = start;
        while k < end {
            let t = &self.toks[k];
            if t.punct("(") {
                out.push(FormUnit::Group);
                k = self.close(k) + 1;
                continue;
            }
            let dot = |i: Option<usize>| {
                i.and_then(|i| self.toks.get(i))
                    .is_some_and(|t| t.text == ".")
            };
            let qualified = dot(k.checked_sub(1)) || dot(Some(k + 1));
            let word = t.kind == TokenKind::Word
                || (t.kind == TokenKind::Identifier && t.text.starts_with(char::is_alphabetic));
            out.push(if word && !qualified {
                FormUnit::Word(t.text.to_uppercase())
            } else if matches!(t.kind, TokenKind::Punctuation | TokenKind::Operator)
                || t.class == TokenClass::Operator
            {
                FormUnit::Punct(t.text.to_owned())
            } else {
                FormUnit::Other
            });
            k += 1;
        }
        out
    }

    /// After this token an expression starts.
    fn expression_start(&self, t: &Tok<'_>) -> bool {
        t.punct(",")
            || t.punct("(")
            || t.class == TokenClass::Operator
            || t.kind == TokenKind::Operator
            || (t.keyword() && !t.is(&self.rules.alias))
    }

    fn expression(&self, last: Option<&Tok<'_>>) -> Vec<Slot> {
        if last.is_none_or(|t| self.expression_start(t)) {
            EXPRESSION.to_vec()
        } else {
            vec![Slot::Keyword]
        }
    }
}

/// What the forms of a call allow at the cursor.
#[derive(Default)]
struct FormSlots {
    start: Vec<ParamSlot>,
    goes_on: bool,
    keywords: bool,
}

fn slots_of(param: ParamSlot) -> &'static [Slot] {
    match param {
        ParamSlot::Expression | ParamSlot::List => &EXPRESSION,
        ParamSlot::Type => &[Slot::Type],
        ParamSlot::Keyword => &[Slot::Keyword],
        ParamSlot::Name => &[Slot::NewName],
        ParamSlot::Unknown => &[Slot::Unknown],
    }
}

impl<'s> Profile<'s> {
    /// The tokens of `sql` with their classes, comments included.
    fn classified<'a>(&self, sql: &'a str) -> Result<Vec<Tok<'a>>> {
        let tokens = self.tokens(sql)?;
        let classes = classify(self, sql, &tokens);
        // Every token but whitespace has a class, in the same order.
        Ok(tokens
            .iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .zip(classes)
            .map(|(t, c)| {
                let text = &sql[t.start..t.end];
                Tok {
                    text,
                    up: if t.kind == TokenKind::Word {
                        text.to_uppercase()
                    } else {
                        String::new()
                    },
                    kind: t.kind,
                    class: c.class,
                    start: t.start,
                    end: t.end,
                    unterminated: t.unterminated,
                }
            })
            .collect())
    }

    /// The range of the statement (or batch) around the offset.
    fn unit_around(&self, sql: &str, offset: usize) -> Result<(usize, usize)> {
        let units = self.split(sql)?;
        let Some(unit) = unit_at(&units, offset).map(|k| &units[k]) else {
            return Ok((offset, offset));
        };
        if offset > unit.end {
            // Behind a terminator the next statement starts.
            let ended = self.tokens(sql)?.iter().any(|t| {
                unit.end <= t.start
                    && t.start < offset
                    && matches!(
                        t.kind,
                        TokenKind::Terminator
                            | TokenKind::BatchSeparator
                            | TokenKind::DelimiterCommand
                    )
            });
            if ended {
                return Ok((offset, offset));
            }
        }
        Ok((unit.start, unit.end.max(offset)))
    }

    fn call_signature(
        &self,
        st: &Statement<'_, '_>,
        cursor: usize,
    ) -> (Option<CallSignature<'s>>, Option<FormSlots>) {
        struct Open {
            call: Option<Call>,
            arguments: usize,
            separated: bool,
            at: usize,
        }
        let mut stack: Vec<Open> = Vec::new();
        for (i, t) in st.toks[..cursor].iter().enumerate() {
            if t.punct("(") {
                stack.push(Open {
                    call: st.is_call(i).then(|| Call {
                        function: st.toks[i - 1].text.to_owned(),
                        argument: None,
                    }),
                    arguments: 0,
                    separated: false,
                    at: i,
                });
            } else if t.punct(")") {
                stack.pop();
            } else if let depth = stack.len()
                && let Some(open) = stack.last_mut()
            {
                if t.punct(",") {
                    open.arguments += 1;
                } else if t.is_in(words::ARGUMENT_SEPARATORS) && st.depths[i] == depth as i64 {
                    open.separated = true;
                }
            }
        }
        let Some(start) = stack.last().filter(|o| o.call.is_some()).map(|o| o.at + 1) else {
            return (None, None);
        };
        let mut calls = stack.into_iter().rev().filter_map(|o| {
            o.call.map(|c| Call {
                argument: (!o.separated).then_some(o.arguments),
                ..c
            })
        });
        let call = calls.next().expect("the innermost is a call");
        let functions = self.functions_named(&call.function);
        let mut signature = CallSignature {
            signatures: functions
                .iter()
                .rfind(|f| !f.construct && !f.internal)
                .map(|f| f.signatures.clone()),
            call,
            params: Vec::new(),
            outer: calls.collect(),
        };
        let forms: Vec<_> = functions
            .iter()
            .flat_map(|f| f.forms.iter().copied())
            .filter(|f| f.parens != Parens::None)
            .collect();
        if forms.is_empty() {
            return (Some(signature), None);
        }
        let units = st.call_units(start, cursor);
        let mut allowed = FormSlots::default();
        for (n, form) in forms.iter().enumerate() {
            let own = form.keywords();
            let others: HashSet<&str> = forms
                .iter()
                .enumerate()
                .filter(|(m, _)| *m != n)
                .flat_map(|(_, f)| f.keywords())
                .filter(|w| !own.contains(w))
                .collect();
            for candidate in form.candidates(&units, &others, words::VALUES) {
                match candidate {
                    Candidate::Keyword(_) => allowed.keywords = true,
                    Candidate::Param { part, start } => {
                        let Part::Param { name, slot, values } = part else {
                            continue;
                        };
                        let param = CallParameter {
                            name,
                            slot: *slot,
                            values,
                        };
                        if !signature.params.contains(&param) {
                            signature.params.push(param);
                        }
                        if start {
                            allowed.start.push(*slot);
                        } else {
                            allowed.goes_on = true;
                        }
                    }
                }
            }
        }
        let some = !signature.params.is_empty() || allowed.keywords;
        (Some(signature), some.then_some(allowed))
    }

    /// Whether a type fits at `cut..end` of the statement: a type spelling placed there is classed `type`.
    fn type_position(&self, text: &str, cut: usize, end: usize) -> Result<bool> {
        let catalog = self.catalog();
        let Some(word) = words::PLAIN_TYPES
            .iter()
            .copied()
            .find(|w| catalog.is_plain_type(w))
            .or_else(|| catalog.plain_type())
        else {
            return Ok(false);
        };
        let probe = format!("{} {word} {}", &text[..cut], &text[end..]);
        Ok(self
            .classified(&probe)?
            .iter()
            .any(|t| t.start == cut + 1 && t.class == TokenClass::Type))
    }

    /// What fits at byte `offset` of `sql` (a script or a statement, complete or not). An offset inside a character is
    /// taken as its start, one behind the end as the end. Fails with `NotFound` when the engine has no lexical spec.
    pub fn complete(&self, sql: &str, offset: usize) -> Result<Completion<'s>> {
        let mut offset = offset.min(sql.len());
        while !sql.is_char_boundary(offset) {
            offset -= 1;
        }
        let mut answer = Completion {
            slots: vec![Slot::Unknown],
            qualifier: None,
            relations: Vec::new(),
            ctes: Vec::new(),
            replace: (offset, offset),
            signature: None,
        };
        let (base, unit_end) = self.unit_around(sql, offset)?;
        let text = &sql[base..unit_end];
        let pos = offset - base;
        let all = self.classified(text)?;
        // Inside a string, a comment, a number or a variable there is nothing to complete.
        let nothing = all
            .iter()
            .filter(|t| t.kind != TokenKind::Identifier)
            .any(|t| {
                let inside = t.start < pos && (pos < t.end || (pos == t.end && t.unterminated));
                let literal = t.comment()
                    || matches!(
                        t.class,
                        TokenClass::String | TokenClass::Unterminated | TokenClass::Number
                    );
                let variable = matches!(t.kind, TokenKind::Variable | TokenKind::Parameter);
                (inside && literal) || (variable && t.start < pos && pos <= t.end)
            });
        // Nor behind a variable's prefix without a name yet (`@`).
        let prefix = || -> Result<bool> {
            if text[..pos]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
            {
                return Ok(false);
            }
            let probe = format!("{}x", &text[..pos]);
            Ok(self
                .classified(&probe)?
                .iter()
                .filter(|t| !t.comment())
                .find(|t| t.start < pos && pos < t.end)
                .is_some_and(|t| matches!(t.kind, TokenKind::Variable | TokenKind::Parameter)))
        };
        if nothing || prefix()? {
            answer.slots.clear();
            return Ok(answer);
        }
        let Some(rules) = self.completion_rules() else {
            return Ok(answer);
        };
        let st = Statement::new(&all, rules);
        let toks = &st.toks;
        let current = toks
            .iter()
            .position(|t| t.start < pos && pos <= t.end && t.is_name());
        let typed = current.map_or((pos, pos), |k| (toks[k].start, toks[k].end));
        answer.replace = (base + typed.0, base + typed.1);
        // The first token behind the cursor (the one being typed included).
        let cursor = current
            .or_else(|| toks.iter().position(|t| t.start >= pos))
            .unwrap_or(toks.len());
        let (signature, form_slots) = self.call_signature(&st, cursor);
        answer.signature = signature;
        if cursor == 0 {
            answer.slots = vec![Slot::Keyword];
            return Ok(answer);
        }

        let before = &toks[cursor - 1];
        let level = st.depths[cursor - 1] + i64::from(before.punct("("));
        let lo = st.level_start(cursor, level);
        let hi = st.level_end(cursor, level);
        answer.ctes = st.ctes();
        answer.relations = scope(&st, (lo, hi), cursor, level, &answer.ctes, current);

        let prev: Vec<usize> = (lo..cursor).filter(|&k| st.depths[k] == level).collect();
        let last = prev.last().map(|&k| &toks[k]);
        let chosen = st.choose_clause(lo, cursor, level);

        // `name.` before the cursor
        if let [.., name, dot] = prev[..]
            && st.dot(dot)
            && toks[name].is_name()
        {
            let qualifier = toks[name].name();
            if let Some((clause, after)) = chosen
                && clause.slot == ClauseSlot::Relation
            {
                let items: Vec<_> = prev.iter().filter(|&&k| k >= after).collect();
                if items.len() <= 2 || toks[*items[items.len() - 3]].punct(",") {
                    // The tables of that schema.
                    answer.qualifier = Some(Qualifier {
                        text: qualifier,
                        relation: None,
                    });
                    answer.slots = vec![Slot::Relation];
                    return Ok(answer);
                }
            }
            let relation = named_by(&qualifier, &answer.relations);
            answer.slots = if relation.is_some() {
                vec![Slot::Column]
            } else {
                vec![Slot::Table, Slot::Column, Slot::Function]
            };
            answer.qualifier = Some(Qualifier {
                text: qualifier,
                relation,
            });
            return Ok(answer);
        }

        if self.type_position(text, typed.0, typed.1)? {
            answer.slots = vec![Slot::Type];
            return Ok(answer);
        }

        let opener = if level == 0 { None } else { st.opener_of(lo) };
        let in_call = opener.is_some_and(|o| st.is_call(o));
        // FROM in TRIM(... FROM x) separates arguments, it opens no clause.
        let chosen = chosen.filter(|_| !in_call);
        let item_start = last.is_none_or(|t| t.punct(","));
        if let Some(opener) = opener
            && chosen.is_none()
        {
            let named = opener >= 1 && toks[opener - 1].is_name();
            if named && opener >= 2 && toks[opener - 2].is_in(words::ROUTINES) {
                answer.slots = vec![if item_start {
                    Slot::NewName
                } else if prev.len() == 1 || toks[prev[prev.len() - 2]].punct(",") {
                    Slot::Type
                } else {
                    Slot::Unknown
                }];
                return Ok(answer);
            }
            // INSERT INTO t (, CREATE INDEX i ON t (, REFERENCES t (
            if named && !in_call {
                let mut k = opener - 1;
                while k >= 2 && st.dot(k - 1) {
                    k -= 2;
                }
                if k >= 1 && toks[k - 1].is_in(words::COLUMNS_OF) {
                    answer.slots = vec![if item_start {
                        Slot::Column
                    } else {
                        Slot::Keyword
                    }];
                    return Ok(answer);
                }
            }
            if in_call {
                answer.slots = if last.is_some_and(|t| t.is(words::USING)) {
                    vec![Slot::Unknown]
                } else {
                    st.expression(last)
                };
                if let Some(form) = form_slots {
                    let mut slots: Vec<Slot> = form
                        .start
                        .iter()
                        .flat_map(|&p| slots_of(p))
                        .copied()
                        .collect();
                    if form.goes_on {
                        slots.append(&mut answer.slots);
                    }
                    if form.keywords {
                        slots.push(Slot::Keyword);
                    }
                    slots.sort_unstable();
                    slots.dedup();
                    if slots.len() > 1 {
                        slots.retain(|s| *s != Slot::Unknown);
                    }
                    answer.slots = slots;
                }
                return Ok(answer);
            }
            // Plain parentheses go on with the expression around them.
            if !toks
                .get(lo)
                .is_some_and(|t| t.is_in(words::SUBQUERY_STARTS))
            {
                let outer = if level > 1 {
                    st.level_start(opener, level - 1)
                } else {
                    0
                };
                if let Some((clause, _)) = st.choose_clause(outer, opener, level - 1)
                    && clause.slot == ClauseSlot::Expression
                {
                    answer.slots = st.expression(last);
                    return Ok(answer);
                }
            }
        }
        if let Some((clause, after)) = chosen {
            answer.slots = clause_slots(&st, clause, after, &prev);
        }
        Ok(answer)
    }

    /// `complete` as JSON, like `dbspecs show complete --json`: `{"slots": [slot], "qualifier": {"text", "relation"} or
    /// null, "relations": [{"name", "kind", "alias"?, "columns"?}], "ctes": [{"name", "columns"?}], "replace":
    /// {"start", "end", "text"}, "signature": {"function", "argument", "signatures"?, "params"?, "outer"} or null}`,
    /// offsets in bytes.
    pub fn complete_json(&self, sql: &str, offset: usize) -> Result<String> {
        let c = self.complete(sql, offset)?;
        let with_columns = |mut v: Value, columns: &Option<Vec<String>>| {
            if let Some(columns) = columns {
                v["columns"] = json!(columns);
            }
            v
        };
        let relation = |r: &Relation| {
            let mut v = json!({"name": r.name, "kind": r.kind.as_str()});
            if let Some(alias) = &r.alias {
                v["alias"] = json!(alias);
            }
            with_columns(v, &r.columns)
        };
        let call = |c: &Call| json!({"function": c.function, "argument": c.argument});
        let signature = c.signature.as_ref().map(|s| {
            let mut v = call(&s.call);
            v["outer"] = s.outer.iter().map(call).collect();
            if let Some(signatures) = &s.signatures {
                v["signatures"] = json!(signatures);
            }
            if !s.params.is_empty() {
                v["params"] = s
                    .params
                    .iter()
                    .map(|p| {
                        let mut v = json!({"name": p.name, "slot": p.slot.as_str()});
                        if !p.values.is_empty() {
                            v["values"] = json!(p.values);
                        }
                        v
                    })
                    .collect();
            }
            v
        });
        let (start, end) = c.replace;
        Ok(json!({
            "slots": c.slots.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            "qualifier": c.qualifier.as_ref().map(|q| json!({
                "text": q.text, "relation": q.relation.map(|r| relation(&c.relations[r])),
            })),
            "relations": c.relations.iter().map(relation).collect::<Vec<_>>(),
            "ctes": c.ctes.iter().map(|c| with_columns(json!({"name": c.name}), &c.columns)).collect::<Vec<_>>(),
            "replace": {"start": start, "end": end, "text": &sql[start..end]},
            "signature": signature,
        })
        .to_string())
    }
}

/// The relations the cursor sees: those of its branch and of the enclosing levels, but across a derived table only with
/// the lateral word.
fn scope(
    st: &Statement<'_, '_>,
    (mut lo, mut hi): (usize, usize),
    cursor: usize,
    level: i64,
    ctes: &[Cte],
    typing: Option<usize>,
) -> Vec<Relation> {
    let toks = &st.toks;
    let own = lo;
    let mut found: Vec<Reference> = Vec::new();
    let mut at = cursor;
    loop {
        let opener = st.opener_of(lo);
        // No clauses inside a call: EXTRACT(x FROM d).
        if !opener.is_some_and(|o| st.is_call(o)) {
            let (from, to) = st.branch(lo, hi, at);
            for r in st.relations(from, to, ctes, typing) {
                // The derived table the cursor is in is not its own relation.
                let around = r.span.is_some_and(|(a, b)| a < cursor && cursor <= b);
                if !around && !found.contains(&r) {
                    found.push(r);
                }
            }
        }
        let Some(opener) = opener else { break };
        if let Some(before) = opener.checked_sub(1).map(|k| &toks[k])
            && !before.is(&st.rules.lateral)
            && (before.is_in(words::DERIVED_AFTER) || before.punct(","))
        {
            break;
        }
        let outer = st.depths[opener];
        at = opener;
        lo = st.level_start(opener, outer);
        hi = st.level_end(opener, outer);
    }
    let mut relations: Vec<Relation> = found.into_iter().map(|r| r.relation).collect();
    let lower = |s: &Option<String>| s.as_deref().unwrap_or("").to_lowercase();
    let plain_table = |r: &Relation| r.kind == RelationKind::Table && lower(&r.alias).is_empty();
    // An INSERT target is not visible in the SELECT that fills it.
    let into: Vec<usize> = (own..cursor).filter(|&k| toks[k].is(words::INTO)).collect();
    let filling = (own..cursor).find(|&k| {
        (toks[k].is(words::SELECT) || toks[k].is(words::WITH))
            && st.depths[k] == level
            && into.iter().any(|&m| m < k)
    });
    if let Some(filling) = filling {
        let targets: Vec<String> = into
            .iter()
            .filter(|&&m| m < filling)
            .map(|&m| toks[m + 1].name().to_lowercase())
            .collect();
        relations.retain(|r| !(plain_table(r) && targets.contains(&lower(&r.name))));
    }
    // UPDATE x ... FROM t x: the target x is the alias, not a table.
    let aliases: Vec<String> = relations
        .iter()
        .map(|r| lower(&r.alias))
        .filter(|a| !a.is_empty())
        .collect();
    relations.retain(|r| !(plain_table(r) && aliases.contains(&lower(&r.name))));
    relations
}

/// The relation a qualifier names: aliases first, then the names of relations without an alias.
fn named_by(qualifier: &str, relations: &[Relation]) -> Option<usize> {
    let wanted = qualifier.to_lowercase();
    let alias = |r: &Relation| {
        r.alias
            .as_deref()
            .filter(|a| !a.is_empty())
            .map(str::to_lowercase)
    };
    relations
        .iter()
        .position(|r| alias(r).unwrap_or_default() == wanted)
        .or_else(|| {
            relations.iter().position(|r| {
                let last = r.name.as_deref().and_then(|n| n.rsplit('.').next());
                alias(r).is_none() && last.is_some_and(|n| n.to_lowercase() == wanted)
            })
        })
}

/// What fits in a clause; `after`: the index behind its opener, `prev`: the tokens before the cursor at its level.
fn clause_slots(
    st: &Statement<'_, '_>,
    clause: &Clause,
    after: usize,
    prev: &[usize],
) -> Vec<Slot> {
    let (toks, rules) = (&st.toks, st.rules);
    let unknown = vec![Slot::Unknown];
    let first = st.skip(after, &rules.skip);
    let stops = |from: usize| {
        prev.iter()
            .any(|&k| k >= from && toks[k].is_in(&rules.stop))
    };
    // The clause ended with a word the rules do not describe.
    if stops(first) || (first == after && stops(after)) {
        return unknown;
    }
    let items: Vec<&Tok<'_>> = prev
        .iter()
        .filter(|&&k| k >= first)
        .map(|&k| &toks[k])
        .collect();
    let last = items.last().copied();
    let new_item = last.is_none_or(|t| t.punct(","));
    let before_last = items.len().checked_sub(2).map(|k| items[k].text);
    let dot = rules.qualifier.as_str();
    match clause.slot {
        ClauseSlot::Relation => {
            if items.iter().any(|t| t.is_in(&rules.not_alias)) {
                unknown
            } else if new_item {
                vec![Slot::Relation]
            } else if !clause.alias {
                let one_name = items.len() == 1
                    || (items.len() >= 3
                        && before_last == Some(dot)
                        && items.iter().all(|t| t.text == dot || t.is_name()));
                if one_name {
                    vec![Slot::Keyword]
                } else {
                    unknown
                }
            } else if last.is_some_and(|t| t.is(&rules.alias)) {
                vec![Slot::NewAlias]
            } else if before_last.is_none_or(|b| b == "," || b == dot)
                || last.is_some_and(|t| t.punct(")"))
            {
                vec![Slot::NewAlias, Slot::Keyword]
            } else {
                vec![Slot::Keyword]
            }
        }
        ClauseSlot::Expression if last.is_some_and(|t| t.is(&rules.alias)) => vec![Slot::NewAlias],
        ClauseSlot::Expression => st.expression(last),
        ClauseSlot::Column if new_item => vec![Slot::Column],
        ClauseSlot::Column => vec![Slot::Keyword],
        ClauseSlot::NewName if last.is_none() => vec![Slot::NewName],
        ClauseSlot::NewName => unknown,
    }
}
