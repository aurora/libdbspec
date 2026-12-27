//! Server errors: where in the statement the server says the error is, what the error is called and what a client
//! can do about it (database-specs README, "Server errors"; reference: `tooling/dbspecs/errors.py`, `errorcodes.py`,
//! `dbspecs show errors`). The rules and the code lists are data (`errors`, `error_codes`).

use std::collections::{BTreeMap, HashMap};

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::highlight::resolve_listed;
use crate::lexer::{Lexer, Token, TokenKind};
use crate::profile::Profile;
use crate::version::{Range, Version, parse_version};

/// An error as the server (or the client library) reported it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerError<'a> {
    /// The error number as decimal text, or the SQLSTATE where the engine identifies errors by it.
    pub code: Option<&'a str>,
    /// The message as the server sent it, nothing a driver adds.
    pub message: Option<&'a str>,
    /// The protocol's position: 1-based, in characters.
    pub position: Option<u32>,
    /// The protocol's line, only if the error is in the statement itself (not in a procedure it called).
    pub line: Option<u32>,
    /// The protocol's severity.
    pub severity: Option<u32>,
}

/// What a location rule says about an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorLocation<'s> {
    /// The range in the statement (bytes); empty at the end of the statement when it ended too early. `None`: the
    /// rule says this error has no location.
    pub range: Option<(usize, usize)>,
    /// The range is the only name in the statement that the message names, not a position the server sent; the error
    /// can come from a routine, trigger or view the statement ran.
    pub hint: bool,
    /// Id of the rule in database-specs.
    pub rule: &'s str,
}

/// What has to be repeated for a retry to succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Retry {
    /// Only the statement was rolled back.
    Statement,
    /// The whole transaction was rolled back.
    Transaction,
}

impl Retry {
    pub fn as_str(self) -> &'static str {
        match self {
            Retry::Statement => "statement",
            Retry::Transaction => "transaction",
        }
    }
}

/// An error's class and its entry in the version's code list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorInfo<'s> {
    /// `deadlock`, `duplicate-key`, `syntax`, ... (README, "Error catalogue and classes"); `other`: no rule matches.
    pub class: &'s str,
    /// Set where a retry can succeed.
    pub retry: Option<Retry>,
    /// Id of the class rule; `None` for `other`.
    pub rule: Option<&'s str>,
    /// The symbolic name (`ER_DUP_ENTRY`, `unique_violation`), if the list has the code and names it.
    pub name: Option<&'s str>,
    pub sqlstate: Option<&'s str>,
    /// `client` (the client library's own code), `warning`, `success`; `None` for a server error.
    pub kind: Option<&'s str>,
    /// The default severity of the code, where the list has it.
    pub severity: Option<u32>,
}

// --- the bundle's data ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocationKind {
    NearText,
    NearToken,
    Position,
    End,
    Unterminated,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineSource {
    Group,
    Field,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameMatch {
    Exact,
    Suffix,
}

#[derive(Debug)]
struct LocationRule {
    id: String,
    range: Range,
    codes: Option<Vec<String>>,
    pattern: Option<Regex>,
    kind: LocationKind,
    line: Option<LineSource>,
    from_first_non_space: bool,
    trailing: String,
    cut_after_bytes: Option<usize>,
    ellipsis: Option<String>,
    name: Option<NameMatch>,
    hint: bool,
}

#[derive(Debug)]
struct ClassRule {
    id: String,
    range: Range,
    class: String,
    codes: Option<Vec<String>>,
    code_prefixes: Option<Vec<String>>,
    extended: bool,
    min_severity: Option<u32>,
    pattern: Option<Regex>,
    retry: Option<Retry>,
}

#[derive(Debug, Default)]
pub(crate) struct ErrorRules {
    location: Vec<LocationRule>,
    classes: Vec<ClassRule>,
}

#[derive(Debug)]
struct CodeEntry {
    name: Option<Box<str>>,
    sqlstate: Option<Box<str>>,
    kind: Option<Box<str>>,
    severity: Option<u32>,
    versions: Vec<Range>,
}

/// The codes of an engine; more than one entry per code where its meaning changed between versions.
#[derive(Debug, Default)]
pub(crate) struct ErrorCodes {
    versions: Vec<String>,
    /// Codes are numbers (else texts such as SQLSTATEs, where `01000` is not `1000`).
    numeric: bool,
    codes: HashMap<Box<str>, Vec<CodeEntry>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CodeDoc {
    Number(i64),
    Text(String),
}

impl CodeDoc {
    fn text(&self) -> String {
        match self {
            CodeDoc::Number(n) => n.to_string(),
            CodeDoc::Text(t) => t.to_uppercase(),
        }
    }
}

#[derive(Deserialize)]
struct LocationDoc {
    id: String,
    since: Option<String>,
    until: Option<String>,
    codes: Option<Vec<CodeDoc>>,
    pattern: Option<String>,
    kind: String,
    line: Option<String>,
    lines_from: Option<String>,
    #[serde(default)]
    trailing: String,
    cut_after_bytes: Option<usize>,
    ellipsis: Option<String>,
    name: Option<String>,
    #[serde(default)]
    hint: bool,
}

#[derive(Deserialize)]
struct ClassDoc {
    id: String,
    since: Option<String>,
    until: Option<String>,
    class: String,
    codes: Option<Vec<CodeDoc>>,
    code_prefixes: Option<Vec<String>>,
    #[serde(default)]
    extended: bool,
    min_severity: Option<u32>,
    pattern: Option<String>,
    retry: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ErrorsDoc {
    #[serde(default)]
    location: Vec<LocationDoc>,
    #[serde(default)]
    classes: Vec<ClassDoc>,
}

#[derive(Deserialize)]
struct RangeDoc {
    since: Option<String>,
    until: Option<String>,
}

#[derive(Deserialize)]
struct CodeEntryDoc {
    code: CodeDoc,
    name: Option<Box<str>>,
    sqlstate: Option<Box<str>>,
    kind: Option<Box<str>>,
    severity: Option<u32>,
    #[serde(default)]
    versions: Vec<RangeDoc>,
}

#[derive(Deserialize)]
pub(crate) struct ErrorCodesDoc {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    codes: Vec<CodeEntryDoc>,
}

fn unknown(field: &str, value: &str) -> Error {
    Error::Parse(format!("{field}: unknown {value:?}"))
}

fn pattern(text: Option<String>, groups: usize, field: &str) -> Result<Option<Regex>> {
    let Some(text) = text else { return Ok(None) };
    let regex = Regex::new(&text).map_err(|e| Error::Parse(format!("{field}.pattern: {e}")))?;
    if regex.captures_len() <= groups {
        return Err(Error::Parse(format!(
            "{field}.pattern: fewer than {groups} groups"
        )));
    }
    Ok(Some(regex))
}

fn code_texts(codes: Option<Vec<CodeDoc>>) -> Option<Vec<String>> {
    codes.map(|c| c.iter().map(CodeDoc::text).collect())
}

impl ErrorRules {
    pub(crate) fn from_doc(engine: &str, doc: ErrorsDoc) -> Result<Self> {
        let location = doc
            .location
            .into_iter()
            .map(|r| {
                let field = format!("errors.{engine}.location.{}", r.id);
                let kind = match r.kind.as_str() {
                    "near-text" => LocationKind::NearText,
                    "near-token" => LocationKind::NearToken,
                    "position" => LocationKind::Position,
                    "end" => LocationKind::End,
                    "unterminated" => LocationKind::Unterminated,
                    "none" => LocationKind::None,
                    other => return Err(unknown(&format!("{field}.kind"), other)),
                };
                let line = match r.line.as_deref() {
                    None => None,
                    Some("group") => Some(LineSource::Group),
                    Some("field") => Some(LineSource::Field),
                    Some(other) => return Err(unknown(&format!("{field}.line"), other)),
                };
                let from_first_non_space = match r.lines_from.as_deref() {
                    None => false,
                    Some("first-non-space") => true,
                    Some(other) => return Err(unknown(&format!("{field}.lines_from"), other)),
                };
                let name = match r.name.as_deref() {
                    None => None,
                    Some("exact") => Some(NameMatch::Exact),
                    Some("suffix") => Some(NameMatch::Suffix),
                    Some(other) => return Err(unknown(&format!("{field}.name"), other)),
                };
                let reads_text = matches!(kind, LocationKind::NearText | LocationKind::NearToken);
                if reads_text && r.pattern.is_none() {
                    return Err(Error::Parse(format!("{field}: no pattern")));
                }
                let groups = if line == Some(LineSource::Group) {
                    2
                } else {
                    usize::from(reads_text)
                };
                Ok(LocationRule {
                    range: Range::parse(r.since.as_deref(), r.until.as_deref(), &field)?,
                    codes: code_texts(r.codes),
                    pattern: pattern(r.pattern, groups, &field)?,
                    kind,
                    line,
                    from_first_non_space,
                    trailing: r.trailing,
                    cut_after_bytes: r.cut_after_bytes,
                    ellipsis: r.ellipsis.filter(|e| !e.is_empty()),
                    name,
                    hint: r.hint,
                    id: r.id,
                })
            })
            .collect::<Result<_>>()?;
        let classes = doc
            .classes
            .into_iter()
            .map(|r| {
                let field = format!("errors.{engine}.classes.{}", r.id);
                Ok(ClassRule {
                    range: Range::parse(r.since.as_deref(), r.until.as_deref(), &field)?,
                    codes: code_texts(r.codes),
                    code_prefixes: r
                        .code_prefixes
                        .map(|p| p.iter().map(|c| c.to_uppercase()).collect()),
                    extended: r.extended,
                    min_severity: r.min_severity,
                    pattern: pattern(r.pattern, 0, &field)?,
                    retry: match r.retry.as_deref() {
                        None => None,
                        Some("statement") => Some(Retry::Statement),
                        Some("transaction") => Some(Retry::Transaction),
                        Some(other) => return Err(unknown(&format!("{field}.retry"), other)),
                    },
                    class: r.class,
                    id: r.id,
                })
            })
            .collect::<Result<_>>()?;
        Ok(ErrorRules { location, classes })
    }
}

impl ErrorCodes {
    pub(crate) fn from_doc(engine: &str, doc: ErrorCodesDoc) -> Result<Self> {
        let field = format!("error_codes.{engine}");
        for v in &doc.versions {
            parse_version(v, &field)?;
        }
        let numeric = doc
            .codes
            .iter()
            .any(|c| matches!(c.code, CodeDoc::Number(_)));
        let mut codes: HashMap<Box<str>, Vec<CodeEntry>> = HashMap::with_capacity(doc.codes.len());
        for c in doc.codes {
            let versions = c
                .versions
                .iter()
                .map(|r| Range::parse(r.since.as_deref(), r.until.as_deref(), &field))
                .collect::<Result<_>>()?;
            codes
                .entry(c.code.text().into_boxed_str())
                .or_default()
                .push(CodeEntry {
                    name: c.name,
                    sqlstate: c.sqlstate,
                    kind: c.kind,
                    severity: c.severity,
                    versions,
                });
        }
        Ok(ErrorCodes {
            versions: doc.versions,
            numeric,
            codes,
        })
    }

    fn entry(&self, code: &str, version: Version) -> Option<&CodeEntry> {
        let listed = &self.versions[resolve_listed(&self.versions, version)?];
        let at = parse_version(listed, "versions").ok()?;
        self.codes
            .get(code)?
            .iter()
            .find(|e| e.versions.iter().any(|r| r.contains(at)))
    }
}

// --- location ---

/// White space as the rules mean it: ASCII only.
const SPACE: [char; 6] = [' ', '\t', '\n', '\x0b', '\x0c', '\r'];
/// A cut inside a character leaves up to three replacement characters.
const MAX_CUT_CHARS: usize = 3;

type Span = (usize, usize);

struct Locator<'a, 's> {
    sql: &'a str,
    /// Every token.
    all: &'a [Token<'s>],
    /// The tokens that are no white space or comment.
    tokens: Vec<&'a Token<'s>>,
    line_starts: Vec<usize>,
}

impl<'a, 's> Locator<'a, 's> {
    fn new(sql: &'a str, all: &'a [Token<'s>]) -> Self {
        Locator {
            sql,
            all,
            tokens: all.iter().filter(|t| !t.kind.trivia()).collect(),
            // Lines end at LF only.
            line_starts: std::iter::once(0)
                .chain(sql.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        }
    }

    fn text(&self, t: &Token<'_>) -> &'a str {
        &self.sql[t.start..t.end]
    }

    /// Just after the last token.
    fn end(&self) -> Span {
        let end = self.tokens.last().map_or(0, |t| t.end);
        (end, end)
    }

    /// 1-based.
    fn line_of(&self, offset: usize) -> u64 {
        self.line_starts.partition_point(|&s| s <= offset) as u64
    }

    /// The tokens on `line`, counted from the first line, or from the first line that is not blank.
    fn on_line(&self, line: Option<u64>, rule: &LocationRule) -> Vec<&'a Token<'s>> {
        let Some(line) = line else {
            return self.tokens.clone();
        };
        let base = if rule.from_first_non_space {
            self.sql
                .find(|c| !SPACE.contains(&c))
                .map_or(0, |i| self.line_of(i) - 1)
        } else {
            0
        };
        self.tokens
            .iter()
            .copied()
            .filter(|t| self.line_of(t.start) == line.saturating_add(base))
            .collect()
    }

    fn near_text(&self, text: &str, line: Option<u64>, rule: &LocationRule) -> Option<Span> {
        if text.is_empty() {
            return Some(self.end());
        }
        let tokens = self.on_line(line, rule);
        let strip = |c: char| SPACE.contains(&c) || rule.trailing.contains(c);
        let sql_end = self.sql.trim_end_matches(strip).len();
        let wanted = text.trim_end_matches(strip);
        // The rest of the statement from the error on: at most one token start gives exactly that.
        let whole: Vec<_> = tokens
            .iter()
            .copied()
            .filter(|t| self.sql[t.start.min(sql_end)..sql_end] == *wanted)
            .collect();
        if !whole.is_empty() {
            return unique(&whole);
        }
        // Only a text the server may have cut: the one token where it starts.
        let text = match rule.ellipsis.as_deref().and_then(|e| text.strip_suffix(e)) {
            Some(cut) => cut,
            None => {
                let limit = rule.cut_after_bytes?;
                if text.len() + MAX_CUT_CHARS < limit {
                    return None;
                }
                text
            }
        };
        let mut cut = text;
        for _ in 0..=MAX_CUT_CHARS {
            if cut.is_empty() {
                break;
            }
            let found: Vec<_> = tokens
                .iter()
                .copied()
                .filter(|t| self.sql[t.start..].starts_with(cut))
                .collect();
            if !found.is_empty() {
                return unique(&found);
            }
            let last = cut.chars().next_back().map_or(0, char::len_utf8);
            cut = &cut[..cut.len() - last];
        }
        None
    }

    /// Every qualified name of `toks` that is not part of a longer one: its range and its parts joined with dots, quoted parts
    /// by their value.
    fn names(&self, toks: &[&Token<'s>]) -> Vec<(Span, String)> {
        let name = |t: &Token<'_>| matches!(t.kind, TokenKind::Identifier | TokenKind::Word);
        let part = |t: &Token<'s>| match (t.kind, &t.value) {
            (TokenKind::Identifier, Some(value)) => value.clone(),
            _ => self.text(t).to_owned(),
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < toks.len() {
            if !name(toks[i]) || (i > 0 && self.text(toks[i - 1]) == ".") {
                i += 1;
                continue;
            }
            let mut text = part(toks[i]);
            let mut j = i;
            while j + 2 < toks.len() && self.text(toks[j + 1]) == "." && name(toks[j + 2]) {
                j += 2;
                text.push('.');
                text.push_str(&part(toks[j]));
            }
            out.push(((toks[i].start, toks[j].end), text));
            i = j + 1;
        }
        out
    }

    fn near_name(&self, tokens: &[&Token<'s>], text: &str, how: NameMatch) -> Option<Span> {
        let names = self.names(tokens);
        for ignore_case in [false, true] {
            let fold = |s: &str| {
                if ignore_case {
                    s.to_uppercase()
                } else {
                    s.to_owned()
                }
            };
            let wanted = fold(text);
            let pick = |fits: &dyn Fn(&str) -> bool| -> Vec<Span> {
                names
                    .iter()
                    .filter(|(_, n)| fits(n))
                    .map(|(span, _)| *span)
                    .collect()
            };
            let mut found = pick(&|n| fold(n) == wanted);
            if found.is_empty() && how == NameMatch::Suffix {
                found = pick(&|n| wanted.ends_with(&format!(".{}", fold(n))));
            }
            match found.as_slice() {
                [] => {}
                [one] => return Some(*one),
                _ => return None,
            }
        }
        None
    }

    fn near_token(&self, text: &str, line: Option<u64>, rule: &LocationRule) -> Option<Span> {
        let tokens = self.on_line(line, rule);
        if let Some(how) = rule.name {
            return self.near_name(&tokens, text, how);
        }
        let upper = text.to_uppercase();
        let steps: [&dyn Fn(&Token<'s>) -> bool; 3] = [
            &|t| self.text(t) == text,
            &|t| t.kind == TokenKind::Identifier && t.value.as_deref() == Some(text),
            &|t| self.text(t).to_uppercase() == upper,
        ];
        for fits in steps {
            let found: Vec<_> = tokens.iter().copied().filter(|t| fits(t)).collect();
            if !found.is_empty() {
                return unique(&found);
            }
        }
        None
    }

    /// The token at a 1-based character position.
    fn position(&self, lexer: &Lexer<'_>, position: u32) -> Span {
        // Position 0 is before the first character: the first token.
        let at = (position as usize).checked_sub(1).map(|chars| {
            self.sql
                .char_indices()
                .nth(chars)
                .map_or(self.sql.len(), |(i, _)| i)
        });
        let Some(i) = at else {
            return self
                .tokens
                .first()
                .map_or_else(|| self.end(), |t| (t.start, t.end));
        };
        if let Some(t) = self
            .all
            .iter()
            .find(|t| t.start <= i && i < t.end && t.kind == TokenKind::Comment && t.unterminated)
        {
            return (t.start, t.end);
        }
        let Some(t) = self.tokens.iter().find(|t| t.end > i) else {
            return self.end();
        };
        if t.kind == TokenKind::String && t.start < i {
            // Inside a string, such as a function body: the token of its text there.
            let inner = lexer.tokens(&self.sql[i..t.end], None);
            return inner
                .iter()
                .find(|k| !k.kind.trivia())
                .map_or((i, i), |k| (i + k.start, t.end.min(i + k.end)));
        }
        (t.start, t.end)
    }
}

fn unique(found: &[&Token<'_>]) -> Option<Span> {
    match found {
        [one] => Some((one.start, one.end)),
        _ => None,
    }
}

impl<'s> Profile<'s> {
    fn error_rules(&self) -> Option<&'s ErrorRules> {
        self.specs().errors.get(self.engine())
    }

    /// The code as the bundle spells it: a number without leading zeros, or a text in upper case.
    fn error_code(&self, code: &str) -> String {
        let numeric = self
            .specs()
            .error_codes
            .get(self.engine())
            .is_none_or(|c| c.numeric);
        match code.trim().parse::<i64>() {
            Ok(n) if numeric => n.to_string(),
            _ => code.trim().to_uppercase(),
        }
    }

    /// Where in `sql` the server says `error` is. `sql` is the statement exactly as sent (one unit after splitting).
    /// `None`: unknown (no rule gives a range; also for messages that are not in English). Fails with `NotFound` when
    /// the engine has no lexical spec.
    pub fn locate_error(
        &self,
        sql: &str,
        error: &ServerError<'_>,
    ) -> Result<Option<ErrorLocation<'s>>> {
        let Some(rules) = self.error_rules() else {
            return Ok(None);
        };
        let code = error.code.map(|c| self.error_code(c));
        let message = error.message.unwrap_or("");
        let lexer = self.lexer()?;
        let mut tokens: Option<Vec<Token<'_>>> = None;
        for rule in &rules.location {
            if !rule.range.contains(self.version())
                || rule
                    .codes
                    .as_ref()
                    .is_some_and(|codes| !code.as_ref().is_some_and(|c| codes.contains(c)))
            {
                continue;
            }
            let captures = match &rule.pattern {
                None => None,
                Some(p) => match p.captures(message) {
                    Some(c) => Some(c),
                    None => continue,
                },
            };
            if rule.kind == LocationKind::None {
                return Ok(Some(ErrorLocation {
                    range: None,
                    hint: false,
                    rule: &rule.id,
                }));
            }
            let group = |n: usize| {
                captures
                    .as_ref()
                    .and_then(|c| c.get(n))
                    .map_or("", |m| m.as_str())
            };
            let line = match rule.line {
                None => None,
                Some(LineSource::Group) if group(2).is_empty() => continue,
                // A number too large for a line is no line of the statement.
                Some(LineSource::Group) => Some(group(2).parse().unwrap_or(u64::MAX)),
                Some(LineSource::Field) => match error.line {
                    Some(line) => Some(u64::from(line)),
                    None => continue,
                },
            };
            let locator = Locator::new(sql, tokens.get_or_insert_with(|| lexer.tokens(sql, None)));
            let range = match rule.kind {
                LocationKind::Position => match error.position {
                    Some(position) => Some(locator.position(&lexer, position)),
                    None => continue,
                },
                LocationKind::End => Some(locator.end()),
                LocationKind::Unterminated => locator
                    .all
                    .iter()
                    .rfind(|t| t.unterminated)
                    .map(|t| (t.start, t.end)),
                LocationKind::NearText => locator.near_text(group(1), line, rule),
                LocationKind::NearToken => locator.near_token(group(1), line, rule),
                LocationKind::None => unreachable!("returned above"),
            };
            if range.is_some() {
                return Ok(Some(ErrorLocation {
                    range,
                    hint: rule.hint,
                    rule: &rule.id,
                }));
            }
        }
        Ok(None)
    }

    /// The location as JSON, like `dbspecs show errors --sql --json` (its `location`): `{"start", "end", "text",
    /// "rule", "hint"?}`, `{"rule"}` for an error without a location, `null` for an unknown one.
    pub fn locate_error_json(&self, sql: &str, error: &ServerError<'_>) -> Result<String> {
        let value = match self.locate_error(sql, error)? {
            None => Value::Null,
            Some(l) => {
                let mut out = json!({"rule": l.rule});
                if let Some((start, end)) = l.range {
                    out["start"] = start.into();
                    out["end"] = end.into();
                    out["text"] = sql[start..end].into();
                    if l.hint {
                        out["hint"] = true.into();
                    }
                }
                out
            }
        };
        Ok(value.to_string())
    }

    /// The class of an error (what a client can do about it) and its name in the version's code list.
    pub fn error_info(&self, error: &ServerError<'_>) -> ErrorInfo<'s> {
        let code = error.code.map(|c| self.error_code(c));
        let entry = code.as_ref().and_then(|c| {
            self.specs()
                .error_codes
                .get(self.engine())?
                .entry(c, self.version())
        });
        let mut info = ErrorInfo {
            class: "other",
            retry: None,
            rule: None,
            name: entry.and_then(|e| e.name.as_deref()),
            sqlstate: entry.and_then(|e| e.sqlstate.as_deref()),
            kind: entry.and_then(|e| e.kind.as_deref()),
            severity: entry.and_then(|e| e.severity),
        };
        let severity = error.severity.or(info.severity);
        let matches = |r: &ClassRule| {
            if r.codes.is_some() || r.code_prefixes.is_some() {
                let Some(code) = &code else { return false };
                let listed = |c: &String| r.codes.as_ref().is_some_and(|codes| codes.contains(c));
                let primary = || {
                    r.extended
                        && code
                            .parse::<i64>()
                            .is_ok_and(|n| listed(&(n & 0xff).to_string()))
                };
                let prefixed = || {
                    r.code_prefixes
                        .as_ref()
                        .is_some_and(|p| p.iter().any(|p| code.starts_with(p.as_str())))
                };
                if !(listed(code) || primary() || prefixed()) {
                    return false;
                }
            }
            r.min_severity
                .is_none_or(|min| severity.is_some_and(|s| s >= min))
                && r.pattern
                    .as_ref()
                    .is_none_or(|p| p.is_match(error.message.unwrap_or("")))
        };
        let rule = self.error_rules().and_then(|rules| {
            rules
                .classes
                .iter()
                .find(|r| r.range.contains(self.version()) && matches(r))
        });
        if let Some(rule) = rule {
            info.class = &rule.class;
            info.rule = Some(&rule.id);
            info.retry = rule.retry;
        }
        info
    }

    /// `error_info` as JSON, like `dbspecs show errors --param code= --json` (its `error`, without the code):
    /// `{"class", "retry"?, "rule"?, "name"?, "sqlstate"?, "kind"?, "severity"?}`.
    pub fn error_info_json(&self, error: &ServerError<'_>) -> String {
        let info = self.error_info(error);
        let mut out = json!({"class": info.class});
        let texts: BTreeMap<&str, Option<&str>> = [
            ("retry", info.retry.map(Retry::as_str)),
            ("rule", info.rule),
            ("name", info.name),
            ("sqlstate", info.sqlstate),
            ("kind", info.kind),
        ]
        .into();
        for (key, value) in texts {
            if let Some(value) = value {
                out[key] = value.into();
            }
        }
        if let Some(severity) = info.severity {
            out["severity"] = severity.into();
        }
        out.to_string()
    }
}
