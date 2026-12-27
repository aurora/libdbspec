//! Token classes for highlighting: database-specs' README, "Highlighting" and "Context rules" (reference:
//! `tooling/dbspecs/highlight.py`, `context.py`; `dbspecs show highlight`). A fixed list of classes, the same for
//! every dialect; the dialect only adds data (keyword lists, the context rules, the type and function lists).

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::profile::{KeywordStatus, Profile};
use crate::version::{Range, Version, parse_components, parse_version};

/// The class of a token. The names (`as_str`) are database-specs'.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenClass {
    KeywordReserved,
    KeywordNonreserved,
    /// A data type at a type position (context rules).
    Type,
    /// A function call (context rules).
    Function,
    Identifier,
    IdentifierQuoted,
    String,
    Number,
    CommentLine,
    CommentBlock,
    CommentHint,
    /// An executable comment's markers, or the whole comment where its version gate does not apply.
    CommentExecutable,
    Operator,
    Punctuation,
    Parameter,
    Variable,
    /// A command of the vendor's command-line client, `DELIMITER`, a batch separator.
    ClientCommand,
    /// A string, quoted identifier or comment left open at the end of the input.
    Unterminated,
    Unknown,
}

impl TokenClass {
    pub fn as_str(self) -> &'static str {
        match self {
            TokenClass::KeywordReserved => "keyword.reserved",
            TokenClass::KeywordNonreserved => "keyword.nonreserved",
            TokenClass::Type => "type",
            TokenClass::Function => "function",
            TokenClass::Identifier => "identifier",
            TokenClass::IdentifierQuoted => "identifier.quoted",
            TokenClass::String => "string",
            TokenClass::Number => "number",
            TokenClass::CommentLine => "comment.line",
            TokenClass::CommentBlock => "comment.block",
            TokenClass::CommentHint => "comment.hint",
            TokenClass::CommentExecutable => "comment.executable",
            TokenClass::Operator => "operator",
            TokenClass::Punctuation => "punctuation",
            TokenClass::Parameter => "parameter",
            TokenClass::Variable => "variable",
            TokenClass::ClientCommand => "client-command",
            TokenClass::Unterminated => "unterminated",
            TokenClass::Unknown => "unknown",
        }
    }

    fn is_comment(self) -> bool {
        matches!(
            self,
            TokenClass::CommentLine
                | TokenClass::CommentBlock
                | TokenClass::CommentHint
                | TokenClass::CommentExecutable
        )
    }

    /// What a context rule may turn into `identifier`, `function` or `type`.
    fn is_name(self) -> bool {
        matches!(
            self,
            TokenClass::KeywordNonreserved | TokenClass::Identifier
        )
    }
}

/// A classified token: `start..end` in the input (bytes); whitespace is not classified. A batch separator's range
/// is without the whitespace around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassifiedToken {
    pub class: TokenClass,
    pub start: usize,
    pub end: usize,
    /// The lexer's token kind.
    pub kind: TokenKind,
}

// --- the bundle's data ---

/// A sequence of a context rule: words (compared ignoring case, stored upper case), literal tokens, `$name`,
/// `$variable`.
type Seq = Vec<String>;

#[derive(Debug, Default)]
pub(crate) struct HighlightRules {
    qualifier: Option<String>,
    qualifier_reserved: bool,
    call: Option<String>,
    no_calls_in: Vec<Seq>,
    name_lists: bool,
    names_after: Vec<NamesAfter>,
    name_skip: Vec<Seq>,
    not_names: HashSet<String>,
    type_after: Vec<TypeAfter>,
    types_in_calls: Vec<TypesInCall>,
    column_lists: Vec<Seq>,
    definition_after: Vec<DefinitionAfter>,
    not_columns: HashSet<String>,
}

#[derive(Debug)]
struct NamesAfter {
    after: Seq,
    unless_after: HashSet<String>,
    calls: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Usage {
    Column,
    Cast,
}

#[derive(Debug)]
struct TypeAfter {
    after: Seq,
    within: Vec<Seq>,
    usage: Usage,
}

#[derive(Debug)]
struct TypesInCall {
    function: String,
    after: Option<Seq>,
    argument: Option<usize>,
}

#[derive(Debug)]
struct DefinitionAfter {
    after: Seq,
    within: Vec<Seq>,
}

/// A spelling of a data type (`DOUBLE PRECISION`: upper-case words) and where it is valid.
#[derive(Debug)]
struct Spelling {
    words: Vec<String>,
    column: Vec<Range>,
    /// `None`: the engine has no CAST; the column ranges count.
    cast: Option<Vec<Range>>,
}

#[derive(Debug, Default)]
pub(crate) struct TypeList {
    versions: Vec<String>,
    spellings: Vec<Spelling>,
}

#[derive(Debug)]
struct Function {
    name: String,
    versions: Vec<Range>,
    internal: bool,
    construct: bool,
}

#[derive(Debug, Default)]
pub(crate) struct FunctionList {
    versions: Vec<String>,
    functions: Vec<Function>,
}

#[derive(Deserialize)]
pub(crate) struct ContextDoc {
    #[serde(default)]
    highlight: Map<String, Value>,
}

#[derive(Deserialize)]
struct RangeDoc {
    since: Option<String>,
    until: Option<String>,
}

#[derive(Deserialize)]
struct SpellingDoc {
    name: String,
    #[serde(default)]
    column: Vec<RangeDoc>,
    cast: Option<Vec<RangeDoc>>,
}

#[derive(Deserialize)]
struct TypeDoc {
    #[serde(default)]
    spellings: Vec<SpellingDoc>,
}

#[derive(Deserialize)]
pub(crate) struct TypeListDoc {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    types: Vec<TypeDoc>,
}

#[derive(Deserialize)]
struct FunctionDoc {
    name: String,
    #[serde(default)]
    versions: Vec<RangeDoc>,
    #[serde(default)]
    internal: bool,
    #[serde(default)]
    construct: bool,
}

#[derive(Deserialize)]
pub(crate) struct FunctionListDoc {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    functions: Vec<FunctionDoc>,
}

#[derive(Deserialize)]
struct GrammarDoc {
    #[serde(default)]
    ebnf: String,
    #[serde(default)]
    case_sensitive_keywords: bool,
}

#[derive(Deserialize)]
pub(crate) struct SyntaxDoc {
    #[serde(default)]
    grammars: BTreeMap<String, GrammarDoc>,
}

fn ranges(docs: Vec<RangeDoc>, field: &str) -> Result<Vec<Range>> {
    docs.into_iter()
        .map(|r| Range::parse(r.since.as_deref(), r.until.as_deref(), field))
        .collect()
}

impl TypeList {
    pub(crate) fn from_doc(engine: &str, doc: TypeListDoc) -> Result<Self> {
        let field = format!("types.{engine}");
        let mut spellings = Vec::new();
        for t in doc.types {
            for s in t.spellings {
                spellings.push(Spelling {
                    words: s.name.split_whitespace().map(str::to_uppercase).collect(),
                    column: ranges(s.column, &field)?,
                    cast: s.cast.map(|c| ranges(c, &field)).transpose()?,
                });
            }
        }
        Ok(TypeList {
            versions: doc.versions,
            spellings,
        })
    }
}

impl FunctionList {
    pub(crate) fn from_doc(engine: &str, doc: FunctionListDoc) -> Result<Self> {
        let field = format!("functions.{engine}");
        let functions = doc
            .functions
            .into_iter()
            .map(|f| {
                Ok(Function {
                    name: f.name.to_uppercase(),
                    versions: ranges(f.versions, &field)?,
                    internal: f.internal,
                    construct: f.construct,
                })
            })
            .collect::<Result<_>>()?;
        Ok(FunctionList {
            versions: doc.versions,
            functions,
        })
    }
}

/// The keywords (`'WORD'` literals) of the grammars of an engine, upper case unless the grammar's keywords are
/// case-sensitive; words a grammar excludes (`identifier - 'X'`) are no keywords. Each grammar file on its own.
pub(crate) fn grammar_keywords(
    syntax: BTreeMap<String, SyntaxDoc>,
) -> BTreeMap<String, HashSet<String>> {
    let mut out: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for doc in syntax.into_values() {
        for (engine, grammar) in doc.grammars {
            let words = out.entry(engine).or_default();
            ebnf_keywords(&grammar.ebnf, grammar.case_sensitive_keywords, words);
        }
    }
    out
}

#[derive(Debug, PartialEq)]
enum Ebnf<'a> {
    Quoted(&'a str),
    Name,
    Open,
    Close,
    Minus,
    Other,
}

fn ebnf_tokens(text: &str) -> Vec<Ebnf<'_>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if text[i..].starts_with("/*") {
            i = text[i + 2..].find("*/").map_or(b.len(), |k| i + 2 + k + 2);
        } else if text[i..].starts_with("::=") {
            out.push(Ebnf::Other);
            i += 3;
        } else if c == b'\'' || c == b'"' {
            match text[i + 1..].find(c as char) {
                Some(k) => {
                    out.push(Ebnf::Quoted(&text[i + 1..i + 1 + k]));
                    i += k + 2;
                }
                None => return out, // a broken grammar: what was read so far
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Ebnf::Name);
        } else {
            out.push(match c {
                b'(' => Ebnf::Open,
                b')' => Ebnf::Close,
                b'-' => Ebnf::Minus,
                _ => Ebnf::Other,
            });
            i += 1;
        }
    }
    out
}

fn ebnf_keywords(text: &str, case_sensitive: bool, words: &mut HashSet<String>) {
    let tokens = ebnf_tokens(text);
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            // the item after `-` is excluded: skip it (a parenthesised group as a whole)
            Ebnf::Minus => {
                i += 1;
                if tokens.get(i) == Some(&Ebnf::Open) {
                    let mut depth = 0;
                    while i < tokens.len() {
                        match tokens[i] {
                            Ebnf::Open => depth += 1,
                            Ebnf::Close => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                } else {
                    i += 1;
                }
                continue;
            }
            Ebnf::Quoted(w) => {
                let word = w.as_bytes();
                if !word.is_empty()
                    && (word[0].is_ascii_alphabetic() || word[0] == b'_')
                    && word.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    words.insert(if case_sensitive {
                        (*w).to_owned()
                    } else {
                        w.to_uppercase()
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn seq(value: &Value, field: &str) -> Result<Seq> {
    value
        .as_array()
        .and_then(|a| a.iter().map(|w| w.as_str().map(str::to_owned)).collect())
        .ok_or_else(|| Error::Parse(format!("{field}: not a list of strings")))
}

fn seqs(value: Option<&Value>, field: &str) -> Result<Vec<Seq>> {
    match value {
        None => Ok(Vec::new()),
        Some(v) => v
            .as_array()
            .ok_or_else(|| Error::Parse(format!("{field}: not a list")))?
            .iter()
            .map(|s| seq(s, field))
            .collect(),
    }
}

fn upper_set(value: Option<&Value>, field: &str) -> Result<HashSet<String>> {
    Ok(match value {
        None => HashSet::new(),
        Some(v) => seq(v, field)?
            .into_iter()
            .map(|w| w.to_uppercase())
            .collect(),
    })
}

fn text(value: Option<&Value>, field: &str) -> Result<Option<String>> {
    value
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::Parse(format!("{field}: not a string")))
        })
        .transpose()
}

fn flag(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

impl HighlightRules {
    pub(crate) fn from_doc(dialect: &str, doc: ContextDoc) -> Result<Self> {
        let h = doc.highlight;
        let at = |key: &str| format!("context.{dialect}.highlight.{key}");
        let entries = |key: &str| -> Result<Vec<Map<String, Value>>> {
            match h.get(key) {
                None => Ok(Vec::new()),
                Some(v) => v
                    .as_array()
                    .ok_or_else(|| Error::Parse(format!("{}: not a list", at(key))))?
                    .iter()
                    .map(|e| match e {
                        Value::Object(m) => Ok(m.clone()),
                        Value::Array(_) => {
                            let mut m = Map::new();
                            m.insert("after".into(), e.clone());
                            Ok(m)
                        }
                        _ => Err(Error::Parse(format!("{}: bad entry", at(key)))),
                    })
                    .collect(),
            }
        };
        let after = |m: &Map<String, Value>, key: &str| -> Result<Seq> {
            seq(
                m.get("after")
                    .ok_or_else(|| Error::Parse(format!("{}: no after", at(key))))?,
                &at(key),
            )
        };
        let names_after = entries("names_after")?
            .iter()
            .map(|m| {
                Ok(NamesAfter {
                    after: after(m, "names_after")?,
                    unless_after: upper_set(m.get("unless_after"), &at("names_after"))?,
                    calls: flag(m.get("calls")),
                })
            })
            .collect::<Result<_>>()?;
        let type_after = entries("type_after")?
            .iter()
            .map(|m| {
                let usage = match m.get("usage").and_then(Value::as_str) {
                    None | Some("column") => Usage::Column,
                    Some("cast") => Usage::Cast,
                    Some(other) => {
                        return Err(Error::Parse(format!(
                            "{}: unknown usage {other:?}",
                            at("type_after")
                        )));
                    }
                };
                Ok(TypeAfter {
                    after: after(m, "type_after")?,
                    within: seqs(m.get("in"), &at("type_after"))?,
                    usage,
                })
            })
            .collect::<Result<_>>()?;
        let types_in_calls = entries("types_in_calls")?
            .iter()
            .map(|m| {
                Ok(TypesInCall {
                    function: text(m.get("function"), &at("types_in_calls"))?
                        .unwrap_or_default()
                        .to_uppercase(),
                    after: m
                        .get("after")
                        .map(|a| seq(a, &at("types_in_calls")))
                        .transpose()?,
                    argument: m
                        .get("argument")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize),
                })
            })
            .collect::<Result<_>>()?;
        let definition_after = entries("definition_after")?
            .iter()
            .map(|m| {
                Ok(DefinitionAfter {
                    after: after(m, "definition_after")?,
                    within: seqs(m.get("in"), &at("definition_after"))?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(HighlightRules {
            qualifier: text(h.get("qualifier"), &at("qualifier"))?,
            qualifier_reserved: flag(h.get("qualifier_reserved")),
            call: text(h.get("call"), &at("call"))?,
            no_calls_in: seqs(h.get("no_calls_in"), &at("no_calls_in"))?,
            name_lists: flag(h.get("name_lists")),
            names_after,
            name_skip: seqs(h.get("name_skip"), &at("name_skip"))?,
            not_names: upper_set(h.get("not_names"), &at("not_names"))?,
            type_after,
            types_in_calls,
            column_lists: seqs(h.get("column_lists"), &at("column_lists"))?,
            definition_after,
            not_columns: upper_set(h.get("not_columns"), &at("not_columns"))?,
        })
    }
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
    column_types: Vec<Vec<String>>,
    cast_types: Vec<Vec<String>>,
    functions: HashSet<String>,
}

impl Catalog {
    pub(crate) fn new(
        types: Option<&TypeList>,
        functions: Option<&FunctionList>,
        version: Version,
    ) -> Self {
        let mut catalog = Catalog::default();
        if let Some(list) = types
            && let Some(k) = resolve_listed(&list.versions, version)
        {
            let at = parse_version(&list.versions[k], "versions").expect("resolved");
            let has = |r: &[Range]| r.iter().any(|r| r.contains(at));
            let mut column: Vec<Vec<String>> = Vec::new();
            let mut cast: Vec<Vec<String>> = Vec::new();
            for s in &list.spellings {
                if has(&s.column) && !column.contains(&s.words) {
                    column.push(s.words.clone());
                }
                let in_cast = s.cast.as_deref().map_or(has(&s.column), has);
                if in_cast && !cast.contains(&s.words) {
                    cast.push(s.words.clone());
                }
            }
            column.sort_by_key(|w| std::cmp::Reverse(w.len()));
            cast.sort_by_key(|w| std::cmp::Reverse(w.len()));
            catalog.column_types = column;
            catalog.cast_types = cast;
        }
        if let Some(list) = functions {
            let listed = resolve_listed(&list.versions, version)
                .map(|k| parse_version(&list.versions[k], "versions").expect("resolved"));
            for f in &list.functions {
                let at = if f.construct { Some(version) } else { listed };
                if let Some(at) = at
                    && !(f.internal && !f.construct)
                    && f.versions.iter().any(|r| r.contains(at))
                {
                    catalog.functions.insert(f.name.clone());
                }
            }
        }
        catalog
    }
}

// --- classification ---

const PUNCTUATION: &str = "(),.;[]{}";
const OPERATOR_CHARS: &str = "+-*/%=<>!~^&|#?@:";

/// The class the lexer's token alone gives; `None` for whitespace.
fn token_class(t: &Token<'_>, text: &str, profile: &Profile<'_>) -> Option<TokenClass> {
    use TokenClass as C;
    let k = t.kind;
    if k == TokenKind::Whitespace {
        return None;
    }
    if t.unterminated
        && matches!(
            k,
            TokenKind::String | TokenKind::Identifier | TokenKind::Comment
        )
    {
        return Some(C::Unterminated);
    }
    Some(match k {
        TokenKind::Comment => match t.sub {
            Some("line") => C::CommentLine,
            Some("hint") => C::CommentHint,
            Some("executable") => C::CommentExecutable,
            _ => C::CommentBlock,
        },
        TokenKind::ExecutableOpen | TokenKind::ExecutableClose => C::CommentExecutable,
        TokenKind::String => C::String,
        TokenKind::Identifier => C::IdentifierQuoted,
        TokenKind::Number => C::Number,
        TokenKind::Parameter => C::Parameter,
        TokenKind::Variable => C::Variable,
        TokenKind::ClientCommand | TokenKind::DelimiterCommand | TokenKind::BatchSeparator => {
            C::ClientCommand
        }
        TokenKind::Terminator => C::Punctuation,
        TokenKind::Word => match profile.keyword(text) {
            KeywordStatus::Reserved => C::KeywordReserved,
            KeywordStatus::Nonreserved => C::KeywordNonreserved,
            _ => C::Identifier,
        },
        TokenKind::Operator => C::Operator,
        _ if text.chars().count() == 1 && PUNCTUATION.contains(text) => C::Punctuation,
        _ if text.chars().count() == 1 && OPERATOR_CHARS.contains(text) => C::Operator,
        _ => C::Unknown,
    })
}

/// The class of every token but whitespace, refined by the dialect's context rules.
pub(crate) fn classify(
    profile: &Profile<'_>,
    sql: &str,
    tokens: &[Token<'_>],
) -> Vec<ClassifiedToken> {
    let mut items: Vec<ClassifiedToken> = Vec::with_capacity(tokens.len());
    for t in tokens {
        let Some(class) = token_class(t, &sql[t.start..t.end], profile) else {
            continue;
        };
        let (mut start, mut end) = (t.start, t.end);
        if t.kind == TokenKind::BatchSeparator {
            let s = &sql[start..end];
            start += s.len() - s.trim_start().len();
            end -= s.len() - s.trim_end().len();
            if end < start {
                end = start;
            }
        }
        items.push(ClassifiedToken {
            class,
            start,
            end,
            kind: t.kind,
        });
    }
    if let Some(rules) = profile.highlight_rules() {
        let catalog = profile.catalog();
        let grammar_words = match profile.keywords() {
            Some(k) if !k.complete() => profile.grammar_keywords(),
            _ => None,
        };
        let empty = HashSet::new();
        apply(
            rules,
            catalog,
            grammar_words.unwrap_or(&empty),
            sql,
            &mut items,
        );
    }
    items
}

const BOUNDARY: [TokenKind; 4] = [
    TokenKind::Terminator,
    TokenKind::BatchSeparator,
    TokenKind::DelimiterCommand,
    TokenKind::ClientCommand,
];

/// The significant items (no comments) of one statement.
struct Statement<'a> {
    items: &'a mut [ClassifiedToken],
    idx: Vec<usize>,
    sql: &'a str,
    dot: &'a str,
}

impl Statement<'_> {
    fn len(&self) -> usize {
        self.idx.len()
    }
    fn item(&self, p: usize) -> &ClassifiedToken {
        &self.items[self.idx[p]]
    }
    fn text(&self, p: usize) -> &str {
        let it = self.item(p);
        &self.sql[it.start..it.end]
    }
    fn text_is(&self, p: usize, s: &str) -> bool {
        p < self.len() && self.text(p) == s
    }
    fn kind(&self, p: usize) -> TokenKind {
        self.item(p).kind
    }
    fn word(&self, p: usize) -> bool {
        p < self.len() && self.kind(p) == TokenKind::Word
    }
    fn up(&self, p: usize) -> Option<String> {
        self.word(p).then(|| self.text(p).to_uppercase())
    }
    fn up_in(&self, p: usize, set: &HashSet<String>) -> bool {
        self.up(p).is_some_and(|w| set.contains(&w))
    }
    fn is_name(&self, p: usize) -> bool {
        p < self.len() && matches!(self.kind(p), TokenKind::Word | TokenKind::Identifier)
    }
    fn punct(&self, p: usize) -> Option<&str> {
        (self.kind(p) == TokenKind::Punctuation).then(|| self.text(p))
    }

    /// End of a (qualified) name starting at `p`.
    fn name_end(&self, p: usize) -> Option<usize> {
        if !self.is_name(p) {
            return None;
        }
        let mut q = p + 1;
        while q + 1 < self.len() && self.text(q) == self.dot && self.is_name(q + 1) {
            q += 2;
        }
        Some(q)
    }

    /// End position if `seq` matches at `p`; the start of every `$name` goes to `names`.
    fn matches(
        &self,
        mut p: usize,
        seq: &[String],
        mut names: Option<&mut Vec<usize>>,
    ) -> Option<usize> {
        for el in seq {
            if p >= self.len() {
                return None;
            }
            if el == "$name" {
                if let Some(n) = names.as_deref_mut() {
                    n.push(p);
                }
                p = self.name_end(p)?;
                continue;
            }
            if el == "$variable" {
                if self.kind(p) != TokenKind::Variable {
                    return None;
                }
                p += 1;
                continue;
            }
            if self.word(p) {
                if self.up(p).as_deref() != Some(el.to_uppercase().as_str()) {
                    return None;
                }
            } else if self.text(p) != el {
                return None;
            }
            p += 1;
        }
        Some(p)
    }

    fn skip(&self, p: usize, seqs: &[Seq]) -> usize {
        seqs.iter()
            .find_map(|s| self.matches(p, s, None))
            .unwrap_or(p)
    }
}

struct Context<'a, 'b> {
    st: Statement<'b>,
    rules: &'a HighlightRules,
    catalog: &'a Catalog,
    fixed: HashSet<usize>,
}

impl Context<'_, '_> {
    fn call_follows(&self, p: usize) -> bool {
        let st = &self.st;
        self.rules.call.as_deref().is_some_and(|paren| {
            p + 1 < st.len() && st.text(p + 1) == paren && st.item(p + 1).start == st.item(p).end
        })
    }

    fn set_class(&mut self, p: usize, class: TokenClass, reserved_too: bool) {
        if !self.fixed.insert(p) {
            return;
        }
        let k = self.st.idx[p];
        let it = &mut self.st.items[k];
        if (it.class.is_name() || (reserved_too && it.class == TokenClass::KeywordReserved))
            && it.class != class
        {
            it.class = class;
        }
    }

    fn mark_name(&mut self, p: usize, calls: bool) -> usize {
        if self.st.up_in(p, &self.rules.not_names) {
            return p;
        }
        let Some(q) = self.st.name_end(p) else {
            return p;
        };
        for r in p..q {
            if self.st.is_name(r) && !(calls && r == q - 1 && self.call_follows(r)) {
                self.set_class(r, TokenClass::Identifier, false);
            }
        }
        q
    }

    fn mark_type(&mut self, p: usize, usage: Usage) -> bool {
        let spellings = match usage {
            Usage::Column => &self.catalog.column_types,
            Usage::Cast => &self.catalog.cast_types,
        };
        for spelling in spellings {
            let mut pos = Vec::with_capacity(spelling.len());
            let mut q = p;
            let mut matched = true;
            for (k, w) in spelling.iter().enumerate() {
                if k > 0 && self.st.text_is(q, "(") {
                    let mut depth = 0i64;
                    while q < self.st.len() {
                        match self.st.text(q) {
                            "(" => depth += 1,
                            ")" => depth -= 1,
                            _ => {}
                        }
                        q += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                if self.st.up(q).as_deref() != Some(w.as_str()) {
                    matched = false;
                    break;
                }
                pos.push(q);
                q += 1;
            }
            if matched {
                for r in pos {
                    self.set_class(r, TokenClass::Type, true);
                }
                return true;
            }
        }
        false
    }

    fn after_prefix(&self, prefixes: &[Seq], p: usize) -> bool {
        prefixes.is_empty()
            || (0..=p).any(|r| {
                prefixes
                    .iter()
                    .any(|s| self.st.matches(r, s, None).is_some())
            })
    }

    fn definition(&mut self, p: usize) {
        let p = self.st.skip(p, &self.rules.name_skip);
        if self.st.up_in(p, &self.rules.not_columns) {
            return;
        }
        let q = self.mark_name(p, false);
        if q != p {
            self.mark_type(q, Usage::Column);
        }
    }

    fn operand_before(&self, p: usize, grammar_words: &HashSet<String>) -> bool {
        if p == 0 {
            return false;
        }
        let prev = self.st.item(p - 1);
        matches!(
            prev.kind,
            TokenKind::Number | TokenKind::String | TokenKind::Identifier
        ) || (prev.class == TokenClass::Identifier && !self.st.up_in(p - 1, grammar_words))
            || matches!(prev.class, TokenClass::IdentifierQuoted | TokenClass::Type)
            || (prev.kind == TokenKind::Punctuation && self.st.text(p - 1) == ")")
    }

    fn control_flow(&self, p: usize) -> bool {
        let st = &self.st;
        let (mut depth, mut q) = (0i64, p + 1);
        while q < st.len() {
            match st.punct(q) {
                Some("(") => depth += 1,
                Some(")") => depth -= 1,
                _ => {}
            }
            q += 1;
            if depth == 0 {
                break;
            }
        }
        matches!(st.up(q).as_deref(), Some("THEN" | "DO"))
    }

    fn run(&mut self, grammar_words: &HashSet<String>) {
        let rules = self.rules;
        let n = self.st.len();
        // 1. type positions
        for entry in &rules.type_after {
            for p in 0..n {
                let mut names = Vec::new();
                if let Some(q) = self.st.matches(p, &entry.after, Some(&mut names))
                    && q < n
                    && self.after_prefix(&entry.within, p)
                {
                    for r in names {
                        self.mark_name(r, false);
                    }
                    self.mark_type(q, entry.usage);
                }
            }
        }
        for entry in &rules.types_in_calls {
            for p in 0..n.saturating_sub(1) {
                if self.st.up(p).as_deref() != Some(entry.function.as_str())
                    || self.st.text(p + 1) != "("
                {
                    continue;
                }
                let (mut depth, mut arg, mut q) = (0i64, 1usize, p + 1);
                while q < n {
                    let t = self.st.punct(q).map(str::to_owned);
                    match t.as_deref() {
                        Some("(") => depth += 1,
                        Some(")") => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Some(",") if depth == 1 => {
                            arg += 1;
                            if entry.argument == Some(arg) {
                                self.mark_type(q + 1, Usage::Cast);
                            }
                        }
                        _ => {
                            if depth == 1
                                && let Some(after) = &entry.after
                                && let Some(at) = self.st.matches(q, after, None)
                            {
                                self.mark_type(at, Usage::Cast);
                            }
                        }
                    }
                    if depth == 1 && q == p + 1 && entry.argument == Some(1) {
                        self.mark_type(q + 1, Usage::Cast);
                    }
                    q += 1;
                }
            }
        }
        for prefix in &rules.column_lists {
            for p in 0..n {
                let Some(q) = self.st.matches(p, prefix, None) else {
                    continue;
                };
                let q = self.st.skip(q, &rules.name_skip);
                let q = self.mark_name(q, false);
                if q >= n || self.st.text(q) != "(" {
                    continue;
                }
                let (mut depth, mut item_start) = (0i64, q + 1);
                for r in q..n {
                    match self.st.punct(r) {
                        Some("(") => depth += 1,
                        Some(")") => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Some(",") if depth == 1 => item_start = r + 1,
                        _ => {}
                    }
                    if r == item_start && depth == 1 {
                        self.definition(r);
                    }
                }
            }
        }
        for entry in &rules.definition_after {
            for p in 0..n {
                let mut names = Vec::new();
                if let Some(q) = self.st.matches(p, &entry.after, Some(&mut names))
                    && q < n
                    && !self.fixed.contains(&q)
                    && self.after_prefix(&entry.within, p)
                {
                    for r in names {
                        self.mark_name(r, false);
                    }
                    self.definition(q);
                }
            }
        }
        // 2. names after a word sequence
        for entry in &rules.names_after {
            for p in 0..n {
                let mut names = Vec::new();
                let Some(q) = self.st.matches(p, &entry.after, Some(&mut names)) else {
                    continue;
                };
                if q >= n
                    || self.fixed.contains(&q)
                    || (p > 0 && self.st.up_in(p - 1, &entry.unless_after))
                {
                    continue;
                }
                for r in names {
                    self.mark_name(r, false);
                }
                let start = self.st.skip(q, &rules.name_skip);
                let end = self.mark_name(start, entry.calls);
                if rules.name_lists
                    && end != start
                    && end < n
                    && self.st.text(end) == "("
                    && !(entry.calls && self.call_follows(end - 1))
                {
                    let (mut r, mut listed) = (end + 1, Vec::new());
                    while r + 1 < n
                        && self.st.is_name(r)
                        && matches!(self.st.text(r + 1), "," | ")")
                    {
                        listed.push(r);
                        if self.st.text(r + 1) == ")" {
                            break;
                        }
                        r += 2;
                    }
                    if let Some(&last) = listed.last()
                        && self.st.text(last + 1) == ")"
                    {
                        for r in listed {
                            self.set_class(r, TokenClass::Identifier, false);
                        }
                    }
                }
            }
        }
        // 3. words next to the qualifier
        if let Some(dot) = rules.qualifier.as_deref() {
            for p in 0..n {
                if self.st.text(p) != dot || self.st.kind(p) != TokenKind::Punctuation {
                    continue;
                }
                if p > 0 && self.st.is_name(p - 1) {
                    self.set_class(p - 1, TokenClass::Identifier, false);
                }
                if p + 1 < n && self.st.is_name(p + 1) && !self.call_follows(p + 1) {
                    self.set_class(p + 1, TokenClass::Identifier, rules.qualifier_reserved);
                }
            }
        }
        // 4. calls
        if rules.call.is_some() {
            let no_calls = rules
                .no_calls_in
                .iter()
                .any(|s| self.st.matches(0, s, None).is_some());
            for p in 0..n.saturating_sub(1) {
                let it = *self.st.item(p);
                let reserved_function = it.class == TokenClass::KeywordReserved
                    && self.st.up_in(p, &self.catalog.functions);
                if self.fixed.contains(&p)
                    || it.kind != TokenKind::Word
                    || !self.call_follows(p)
                    || (!it.class.is_name() && !reserved_function)
                {
                    continue;
                }
                if p > 0 {
                    let prev = *self.st.item(p - 1);
                    if (matches!(
                        prev.class,
                        TokenClass::Identifier | TokenClass::IdentifierQuoted
                    ) || prev.kind == TokenKind::Variable)
                        && self.mark_type(p, Usage::Column)
                    {
                        continue;
                    }
                }
                if no_calls || self.operand_before(p, grammar_words) || self.control_flow(p) {
                    continue;
                }
                if reserved_function {
                    let k = self.st.idx[p];
                    self.st.items[k].class = TokenClass::Function;
                    self.fixed.insert(p);
                    continue;
                }
                self.set_class(p, TokenClass::Function, false);
            }
        }
    }
}

fn apply(
    rules: &HighlightRules,
    catalog: &Catalog,
    grammar_words: &HashSet<String>,
    sql: &str,
    items: &mut [ClassifiedToken],
) {
    let mut statements: Vec<Vec<usize>> = Vec::new();
    let mut current = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if BOUNDARY.contains(&it.kind) {
            statements.push(std::mem::take(&mut current));
        } else if !it.class.is_comment() {
            current.push(i);
        }
    }
    statements.push(current);
    let dot = rules.qualifier.as_deref().unwrap_or(".");
    for idx in statements {
        let mut ctx = Context {
            st: Statement {
                items: &mut *items,
                idx,
                sql,
                dot,
            },
            rules,
            catalog,
            fixed: HashSet::new(),
        };
        ctx.run(grammar_words);
    }
}

/// The classified tokens as JSON, like `dbspecs show highlight --json` (its `tokens`): `[{"class", "start",
/// "end", "text"}]`.
pub(crate) fn to_json(sql: &str, items: &[ClassifiedToken]) -> String {
    let out: Vec<Value> = items
        .iter()
        .map(|c| {
            serde_json::json!({"class": c.class.as_str(), "start": c.start, "end": c.end,
                               "text": &sql[c.start..c.end]})
        })
        .collect();
    Value::Array(out).to_string()
}
