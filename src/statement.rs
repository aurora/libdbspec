//! Statement classification: what kind of statement a unit is, from its first words, and what a client needs to know
//! before it sends it (database-specs README, "Statement classification"; reference: `tooling/dbspecs/statements.py`,
//! `dbspecs show statement`). The rules are data (`statements`).

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::profile::Profile;
use crate::version::Range;

/// Whether a statement returns a result set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatementRows {
    Yes,
    No,
    /// On its arguments or the routine it calls.
    Depends,
}

/// What a statement writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatementWrites {
    No,
    Data,
    /// Objects, privileges, persisted settings.
    Schema,
    Depends,
}

/// How a statement behaves in an open transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatementTransaction {
    /// ROLLBACK undoes it.
    Transactional,
    /// It runs, ROLLBACK does not undo it, the transaction stays open.
    NonTransactional,
    /// It commits the open transaction.
    ImplicitCommit,
    /// It fails inside a transaction.
    NotAllowed,
    /// It begins, ends or marks a transaction.
    Control,
    Depends,
}

/// Session state a statement changes besides data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StatementChanges {
    pub current_schema: bool,
    pub settings: bool,
    pub transaction: bool,
}

macro_rules! names {
    ($type:ident { $($variant:ident = $name:literal),* $(,)? }) => {
        impl $type {
            pub fn as_str(self) -> &'static str {
                match self { $($type::$variant => $name),* }
            }

            fn parse(text: &str, field: &str) -> Result<Self> {
                match text {
                    $($name => Ok($type::$variant),)*
                    other => Err(Error::Parse(format!("{field}: unknown {other:?}"))),
                }
            }
        }
    };
}

names!(StatementRows { Yes = "yes", No = "no", Depends = "depends" });
names!(StatementWrites { No = "no", Data = "data", Schema = "schema", Depends = "depends" });
names!(StatementTransaction {
    Transactional = "transactional",
    NonTransactional = "non-transactional",
    ImplicitCommit = "implicit-commit",
    NotAllowed = "not-allowed",
    Control = "control",
    Depends = "depends",
});

impl StatementChanges {
    fn parse(names: &[String], field: &str) -> Result<Self> {
        let mut out = StatementChanges::default();
        for name in names {
            match name.as_str() {
                "current-schema" => out.current_schema = true,
                "settings" => out.settings = true,
                "transaction" => out.transaction = true,
                other => return Err(Error::Parse(format!("{field}: unknown {other:?}"))),
            }
        }
        Ok(out)
    }

    /// The names in the bundle, in its order.
    pub fn names(self) -> Vec<&'static str> {
        [
            (self.current_schema, "current-schema"),
            (self.settings, "settings"),
            (self.transaction, "transaction"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect()
    }
}

/// What the rules say about a statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatementInfo<'s> {
    /// `dml.select`, `ddl.create-table`, `admin.show`, ...
    pub class: &'s str,
    /// Id of the rule in database-specs.
    pub rule: &'s str,
    /// Where the main statement starts (bytes), after a WITH clause, parentheses and the like.
    pub main_start: usize,
    pub rows: StatementRows,
    pub writes: StatementWrites,
    pub transaction: StatementTransaction,
    pub changes: StatementChanges,
}

/// One statement of a unit: `start..end` in the input (bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassifiedStatement<'s> {
    pub start: usize,
    pub end: usize,
    /// `None`: no rule fits, an unknown statement.
    pub info: Option<StatementInfo<'s>>,
}

// --- the bundle's data ---

#[derive(Debug)]
enum Element {
    Word(String),
    Any(Vec<Element>),
    /// An unquoted word or a quoted identifier.
    Name,
    /// A user or local variable.
    Variable,
    /// Up to `MAX_GAP` tokens up to the next element.
    Gap,
}

#[derive(Debug)]
struct Rule {
    id: String,
    class: String,
    range: Range,
    matches: Vec<Vec<Element>>,
    contains: Vec<String>,
    not_contains: Vec<String>,
    rows: StatementRows,
    writes: StatementWrites,
    transaction: StatementTransaction,
    changes: StatementChanges,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Prefix {
    parenthesis: bool,
    with: bool,
    set_statement: bool,
    after_with: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Blocks {
    open: Vec<String>,
    close: Vec<String>,
    not_open_before: Vec<String>,
    not_close_before: Vec<String>,
}

/// A unit is a batch of statements.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Batch {
    blocks: Blocks,
    /// Rules whose statement takes the rest of the batch.
    rest_of_batch: Vec<String>,
    /// Words that continue the statement before the terminator.
    continues: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct StatementRules {
    prefix: Prefix,
    batch: Option<Batch>,
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct RuleDoc {
    id: String,
    class: String,
    since: Option<String>,
    until: Option<String>,
    #[serde(rename = "match")]
    matches: Vec<Vec<Value>>,
    #[serde(default)]
    contains: Vec<String>,
    #[serde(default)]
    not_contains: Vec<String>,
    rows: String,
    writes: String,
    transaction: String,
    #[serde(default)]
    changes: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct StatementsDoc {
    #[serde(default)]
    prefix: Prefix,
    batch: Option<Batch>,
    #[serde(default)]
    rules: Vec<RuleDoc>,
}

fn element(value: &Value, field: &str) -> Result<Element> {
    match value {
        Value::String(s) => Ok(match s.as_str() {
            "*" => Element::Gap,
            "<name>" => Element::Name,
            "<variable>" => Element::Variable,
            word => Element::Word(word.to_owned()),
        }),
        Value::Array(items) => Ok(Element::Any(
            items
                .iter()
                .map(|i| element(i, field))
                .collect::<Result<_>>()?,
        )),
        _ => Err(Error::Parse(format!("{field}: not a word or a list"))),
    }
}

impl StatementRules {
    pub(crate) fn from_doc(engine: &str, doc: StatementsDoc) -> Result<Self> {
        let rules = doc
            .rules
            .into_iter()
            .map(|r| {
                let field = format!("statements.{engine}.{}", r.id);
                let matches = r
                    .matches
                    .iter()
                    .map(|seq| {
                        let seq: Vec<Element> = seq
                            .iter()
                            .map(|e| element(e, &format!("{field}.match")))
                            .collect::<Result<_>>()?;
                        if matches!(seq.last(), Some(Element::Gap)) {
                            return Err(Error::Parse(format!("{field}.match: ends with a gap")));
                        }
                        Ok(seq)
                    })
                    .collect::<Result<_>>()?;
                Ok(Rule {
                    range: Range::parse(r.since.as_deref(), r.until.as_deref(), &field)?,
                    matches,
                    contains: r.contains,
                    not_contains: r.not_contains,
                    rows: StatementRows::parse(&r.rows, &format!("{field}.rows"))?,
                    writes: StatementWrites::parse(&r.writes, &format!("{field}.writes"))?,
                    transaction: StatementTransaction::parse(
                        &r.transaction,
                        &format!("{field}.transaction"),
                    )?,
                    changes: StatementChanges::parse(&r.changes, &format!("{field}.changes"))?,
                    class: r.class,
                    id: r.id,
                })
            })
            .collect::<Result<_>>()?;
        Ok(StatementRules {
            prefix: doc.prefix,
            batch: doc.batch,
            rules,
        })
    }
}

// --- classification ---

/// How many tokens a gap skips at most.
const MAX_GAP: usize = 12;
/// Words a gap does not cross: they start an embedded statement or a body.
const GAP_STOP: [&str; 2] = ["AS", "CREATE"];

/// What the rules see of a significant token.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Word {
    /// An unquoted word in upper case, a system variable's name, punctuation or an operator.
    Text(String),
    Quoted,
    Variable,
    Terminator,
    /// A literal: never matches.
    Literal,
}

impl Word {
    fn is(&self, text: &str) -> bool {
        matches!(self, Word::Text(t) if t == text)
    }

    fn is_in(&self, list: &[String]) -> bool {
        list.iter().any(|w| self.is(w))
    }

    fn is_name(&self) -> bool {
        match self {
            Word::Quoted => true,
            Word::Text(t) => t
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || "_#$".contains(c)),
            _ => false,
        }
    }
}

fn words(sql: &str, tokens: &[&Token<'_>]) -> Vec<Word> {
    tokens
        .iter()
        .map(|t| {
            let text = &sql[t.start..t.end];
            match t.kind {
                TokenKind::Word => Word::Text(text.to_uppercase()),
                TokenKind::Variable if t.sub == Some("system-variable") => {
                    let name = text.trim_start_matches('@');
                    Word::Text(name.rsplit('.').next().unwrap_or(name).to_uppercase())
                }
                TokenKind::Variable => Word::Variable,
                TokenKind::Identifier => Word::Quoted,
                TokenKind::Terminator => Word::Terminator,
                TokenKind::Punctuation | TokenKind::Operator => Word::Text(text.to_owned()),
                _ => Word::Literal,
            }
        })
        .collect()
}

/// The index after the parenthesis group that opens at `i`.
fn close(words: &[Word], i: usize) -> usize {
    let mut depth = 0i64;
    for (j, w) in words.iter().enumerate().skip(i) {
        if w.is("(") {
            depth += 1;
        } else if w.is(")") {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
    }
    words.len()
}

/// The index of the main statement's first word: after `SET STATEMENT ... FOR`, opening parentheses and a WITH
/// clause, as far as the dialect has them.
fn main_start(words: &[Word], prefix: &Prefix, mut i: usize) -> usize {
    let at = |i: usize, text: &str| words.get(i).is_some_and(|w| w.is(text));
    if prefix.set_statement && at(i, "SET") && at(i + 1, "STATEMENT") {
        let mut depth = 0i64;
        for (j, w) in words.iter().enumerate().skip(i + 2) {
            if w.is("(") {
                depth += 1;
            } else if w.is(")") {
                depth -= 1;
            } else if *w == Word::Terminator {
                break;
            } else if depth == 0 && w.is("FOR") {
                i = j + 1;
                break;
            }
        }
    }
    let skip_open = |mut i: usize| {
        while prefix.parenthesis && at(i, "(") {
            i += 1;
        }
        i
    };
    i = skip_open(i);
    if !(prefix.with && at(i, "WITH")) {
        return i;
    }
    i += 1;
    if at(i, "RECURSIVE") {
        i += 1;
    }
    while i < words.len() {
        i += 1; // the name
        if at(i, "(") {
            i = close(words, i);
        }
        if at(i, "AS") {
            i += 1;
        }
        while at(i, "NOT") || at(i, "MATERIALIZED") {
            i += 1;
        }
        if at(i, "(") {
            i = close(words, i);
        }
        // SEARCH ... / CYCLE ...: up to the next CTE or the statement.
        while at(i, "SEARCH") || at(i, "CYCLE") {
            while i < words.len() && !at(i, ",") && !words[i].is_in(&prefix.after_with) {
                i = if at(i, "(") { close(words, i) } else { i + 1 };
            }
        }
        if !at(i, ",") {
            break;
        }
        i += 1;
    }
    skip_open(i)
}

fn fits(element: &Element, word: &Word) -> bool {
    match element {
        Element::Any(items) => items.iter().any(|e| fits(e, word)),
        Element::Name => word.is_name(),
        Element::Variable => *word == Word::Variable,
        Element::Word(text) => word.is(text),
        Element::Gap => false,
    }
}

/// Whether `seq` matches at the start of `words`.
fn matches_at(words: &[Word], seq: &[Element]) -> bool {
    let mut i = 0;
    for (k, element) in seq.iter().enumerate() {
        if matches!(element, Element::Gap) {
            let Some(next) = seq.get(k + 1) else {
                return false;
            };
            // The first token that fits the next element; no backtracking.
            let mut j = i;
            loop {
                if j >= words.len() || j - i > MAX_GAP {
                    return false;
                }
                let word = &words[j];
                if fits(next, word) {
                    break;
                }
                if word.is("(") {
                    if !words.get(j + 1).is_some_and(|w| w.is(")")) {
                        return false;
                    }
                    j += 2;
                    continue;
                }
                if GAP_STOP.iter().any(|w| word.is(w)) {
                    return false;
                }
                j += 1;
            }
            i = j;
            continue;
        }
        if !words.get(i).is_some_and(|w| fits(element, w)) {
            return false;
        }
        i += 1;
    }
    true
}

/// The words on the statement's own parenthesis level: depth 0, or the level a closing parenthesis of a skipped
/// opening one leads to.
fn level_words(words: &[Word]) -> HashSet<&str> {
    let (mut depth, mut floor) = (0i64, 0i64);
    let mut out = HashSet::new();
    for w in words {
        if w.is("(") {
            depth += 1;
        } else if w.is(")") {
            depth -= 1;
            floor = floor.min(depth);
        } else if depth == floor
            && let Word::Text(t) = w
        {
            out.insert(t.as_str());
        }
    }
    out
}

/// The index of the terminator that ends the statement at `i`: the first one outside parentheses and, in a batch,
/// outside blocks.
fn statement_end(words: &[Word], i: usize, batch: Option<&Batch>) -> usize {
    let (mut depth, mut block) = (0i64, 0usize);
    for (j, w) in words.iter().enumerate().skip(i) {
        let next_in = |list: &[String]| words.get(j + 1).is_some_and(|n| n.is_in(list));
        if w.is("(") {
            depth += 1;
        } else if w.is(")") {
            depth -= 1;
        } else if *w == Word::Terminator && depth <= 0 && block == 0 {
            return j;
        } else if let Some(Batch { blocks, .. }) = batch {
            if w.is_in(&blocks.open) && !next_in(&blocks.not_open_before) {
                block += 1;
            } else if w.is_in(&blocks.close) && !next_in(&blocks.not_close_before) {
                block = block.saturating_sub(1);
            }
        }
    }
    words.len()
}

impl<'s> Profile<'s> {
    /// The statements of one unit as a client sends it (after splitting), each with its class and facts: one entry,
    /// unless the dialect's unit is a batch. Empty for a unit without words and for an engine without rules. Fails
    /// with `NotFound` when the engine has no lexical spec.
    pub fn classify(&self, sql: &str) -> Result<Vec<ClassifiedStatement<'s>>> {
        let Some(doc) = self.specs().statements.get(self.engine()) else {
            return Ok(Vec::new());
        };
        let all = self.tokens(sql)?;
        let tokens: Vec<&Token<'_>> = all.iter().filter(|t| !t.kind.trivia()).collect();
        let words = words(sql, &tokens);
        let rule_for = |main: usize, end: usize| {
            let statement = words.get(main..end).filter(|s| !s.is_empty())?;
            let present = level_words(statement);
            let has = |list: &[String]| list.iter().any(|w| present.contains(w.as_str()));
            doc.rules.iter().find(|r| {
                r.range.contains(self.version())
                    && r.matches.iter().any(|seq| matches_at(statement, seq))
                    && (r.contains.is_empty() || has(&r.contains))
                    && !has(&r.not_contains)
            })
        };
        let n = words.len();
        let skip_terminators = |mut i: usize| {
            while words.get(i) == Some(&Word::Terminator) {
                i += 1;
            }
            i
        };
        let mut out = Vec::new();
        let mut i = skip_terminators(0);
        while i < n {
            let main = main_start(&words, &doc.prefix, i);
            let mut end = statement_end(&words, main, doc.batch.as_ref());
            let rule = rule_for(main, end);
            if let Some(batch) = &doc.batch {
                if rule.is_some_and(|r| batch.rest_of_batch.contains(&r.id)) {
                    end = n;
                }
                while end < n {
                    let next = skip_terminators(end);
                    if next < n && words[next].is_in(&batch.continues) {
                        end = statement_end(&words, next + 1, Some(batch));
                    } else {
                        break;
                    }
                }
            } else {
                // A unit that is no batch is one statement; the rules saw its words up to the first terminator.
                end = n;
                while end > i && words[end - 1] == Word::Terminator {
                    end -= 1;
                }
            }
            out.push(ClassifiedStatement {
                start: tokens[i].start,
                end: tokens[end - 1].end,
                info: rule.map(|r| StatementInfo {
                    class: &r.class,
                    rule: &r.id,
                    main_start: tokens[main].start,
                    rows: r.rows,
                    writes: r.writes,
                    transaction: r.transaction,
                    changes: r.changes,
                }),
            });
            if doc.batch.is_none() {
                break;
            }
            i = skip_terminators(end);
        }
        Ok(out)
    }

    /// The statements as JSON, like the `statements` of `dbspecs show statement --json`: `[{"start", "end",
    /// "statement": {"class", "rule", "start", "rows", "writes", "transaction", "changes"?} or null}]`.
    pub fn classify_json(&self, sql: &str) -> Result<String> {
        let out: Vec<Value> = self
            .classify(sql)?
            .iter()
            .map(|s| {
                let info = s.info.map_or(Value::Null, |i| {
                    let mut v = json!({
                        "class": i.class, "rule": i.rule, "start": i.main_start, "rows": i.rows.as_str(),
                        "writes": i.writes.as_str(), "transaction": i.transaction.as_str(),
                    });
                    if i.changes != StatementChanges::default() {
                        v["changes"] = i.changes.names().into();
                    }
                    v
                });
                json!({"start": s.start, "end": s.end, "statement": info})
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }
}
