//! The lexical specs of the bundle (`lexical.<id>`, format 3), as the lexer needs them. How they are applied:
//! database-specs' README, "Lexing and splitting".

use std::collections::BTreeMap;

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::version::{Range, Version};

/// A `when` condition on a session setting.
#[derive(Debug, Clone)]
pub(crate) struct Condition {
    pub(crate) setting: String,
    pub(crate) value: String,
    pub(crate) enables: bool,
}

impl Condition {
    /// The setting's value is a comma-separated list; the condition holds when one item equals `value`, ignoring
    /// case. An unset setting enables nothing and disables nothing.
    pub(crate) fn holds(&self, settings: &BTreeMap<String, String>) -> bool {
        let value = settings.get(&self.setting).or_else(|| {
            settings
                .iter()
                .find(|(k, _)| k.to_lowercase() == self.setting.to_lowercase())
                .map(|(_, v)| v)
        });
        let wanted = self.value.to_lowercase();
        let matched = value.is_some_and(|v| {
            v.split(',')
                .any(|item| item.trim().to_lowercase() == wanted)
        });
        if self.enables { matched } else { !matched }
    }
}

/// Where an entry applies: a version range and an optional condition.
#[derive(Debug, Clone, Default)]
pub(crate) struct Applies {
    pub(crate) range: Range,
    pub(crate) when: Option<Condition>,
}

impl Applies {
    pub(crate) fn to(&self, version: Version, settings: &BTreeMap<String, String>) -> bool {
        self.range.contains(version) && self.when.as_ref().is_none_or(|c| c.holds(settings))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EscapeKind {
    Double,
    Backslash,
}

#[derive(Debug, Clone)]
pub(crate) struct Escape {
    pub(crate) kind: EscapeKind,
    pub(crate) when: Option<Condition>,
}

#[derive(Debug, Clone)]
pub(crate) struct Quote {
    pub(crate) applies: Applies,
    pub(crate) open: String,
    pub(crate) close: String,
    pub(crate) escapes: Vec<Escape>,
    pub(crate) prefix: Option<String>,
    /// Anchored.
    pub(crate) prefix_pattern: Option<Regex>,
    pub(crate) prefix_case_insensitive: bool,
    /// Anchored.
    pub(crate) tag: Option<Regex>,
    pub(crate) kind: Option<String>,
    pub(crate) continuation: bool,
}

impl Quote {
    /// Whether an escape of this kind applies under the session settings.
    pub(crate) fn escape(&self, kind: EscapeKind, settings: &BTreeMap<String, String>) -> bool {
        self.escapes
            .iter()
            .any(|e| e.kind == kind && e.when.as_ref().is_none_or(|c| c.holds(settings)))
    }

    /// No prefix, prefix pattern or tag, and applies to the server and session.
    fn plain(&self, version: Version, settings: &BTreeMap<String, String>) -> bool {
        self.prefix.is_none()
            && self.prefix_pattern.is_none()
            && self.tag.is_none()
            && self.applies.to(version, settings)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentKind {
    Line,
    Block,
    Executable,
    Hint,
}

impl CommentKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            CommentKind::Line => "line",
            CommentKind::Block => "block",
            CommentKind::Executable => "executable",
            CommentKind::Hint => "hint",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Comment {
    pub(crate) applies: Applies,
    pub(crate) kind: CommentKind,
    pub(crate) open: String,
    pub(crate) close: Option<String>,
    pub(crate) requires_trailing_whitespace: bool,
    pub(crate) nestable: bool,
    /// `(min, max)` digits of an executable comment's version.
    pub(crate) version_digits: Option<(usize, usize)>,
    /// `version_excluded`: with a version in this range the comment is a plain one on every server.
    pub(crate) version_excluded: Option<Range>,
}

/// A number, parameter or variable pattern (anchored).
#[derive(Debug, Clone)]
pub(crate) struct Pattern {
    pub(crate) applies: Applies,
    pub(crate) regex: Regex,
    pub(crate) kind: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ClientCommand {
    pub(crate) keyword: String,
    pub(crate) case_insensitive: bool,
    pub(crate) count: bool,
}

/// `generic_operators`: a run of `chars` is one operator token (README, "Lexing and splitting").
#[derive(Debug, Clone)]
pub(crate) struct GenericOperators {
    pub(crate) chars: String,
    pub(crate) strip_trailing: String,
    pub(crate) keep_trailing_with: String,
}

/// What a command of a vendor's command-line client does to the statement being collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandEffect {
    EndsStatement,
    DiscardsStatement,
    Other,
}

impl CommandEffect {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            CommandEffect::EndsStatement => "ends-statement",
            CommandEffect::DiscardsStatement => "discards-statement",
            CommandEffect::Other => "other",
        }
    }
}

/// `statements.client_commands[]`: commands of the vendors' command-line clients (`\G`, `source`, `.tables`).
#[derive(Debug, Clone)]
pub(crate) struct ConsoleCommand {
    pub(crate) applies: Applies,
    pub(crate) forms: Vec<String>,
    pub(crate) case_insensitive: bool,
    /// The form must be followed by whitespace, `;` or the end of the input.
    pub(crate) word: bool,
    /// `position: statement-start` (else `anywhere`).
    pub(crate) statement_start: bool,
    /// `reach: line` (else `form`): the command takes the rest of the line.
    pub(crate) line: bool,
    pub(crate) effect: CommandEffect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    AssignmentList,
    Set,
    Reset,
    Statement,
    Call,
    OptionList,
}

/// One form of statement that changes a setting (`setting_changes[].forms[]`); words upper case.
#[derive(Debug, Clone)]
pub(crate) struct ChangeForm {
    pub(crate) range: Range,
    pub(crate) kind: ChangeKind,
    pub(crate) statement: Vec<String>,
    pub(crate) names: Vec<String>,
    pub(crate) assign: Vec<String>,
    pub(crate) scopes: Vec<String>,
    pub(crate) session_scopes: Vec<String>,
    pub(crate) global_scopes: Vec<String>,
    pub(crate) variable_prefix: String,
    pub(crate) function: String,
    pub(crate) argument: usize,
}

/// `setting_changes[]`: the statements that change a setting a `when` of this spec reads.
#[derive(Debug, Clone)]
pub(crate) struct SettingChange {
    pub(crate) setting: String,
    pub(crate) forms: Vec<ChangeForm>,
}

#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub(crate) applies: Applies,
    /// Word sequences, upper case.
    pub(crate) begin: Vec<Vec<String>>,
    pub(crate) end: Vec<Vec<String>>,
    pub(crate) within: Vec<Vec<String>>,
    pub(crate) at_statement_start: bool,
    pub(crate) nested_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Lexical {
    pub(crate) id: String,
    /// Anchored.
    pub(crate) word: Option<Regex>,
    /// `extra_whitespace` (anchored): one character that is whitespace besides Unicode's `White_Space`.
    pub(crate) extra_whitespace: Option<Regex>,
    /// `identifiers.digit_names_after`: directly after this character behind a word, a word is a name also where a
    /// number matches.
    pub(crate) digit_names_after: Option<String>,
    pub(crate) identifiers: Vec<Quote>,
    /// `identifiers.preferred_quote`: the `open` of the quote a client writes.
    pub(crate) preferred_quote: Option<String>,
    pub(crate) strings: Vec<Quote>,
    pub(crate) comments: Vec<Comment>,
    pub(crate) numbers: Vec<Pattern>,
    pub(crate) parameters: Vec<Pattern>,
    pub(crate) variables: Vec<Pattern>,
    /// Longest first.
    pub(crate) operators: Vec<String>,
    pub(crate) generic_operators: Option<GenericOperators>,
    pub(crate) escape_outside_quotes: bool,
    pub(crate) terminator: String,
    pub(crate) delimiter_command: Option<ClientCommand>,
    pub(crate) batch_separator: Option<ClientCommand>,
    pub(crate) blocks: Vec<Block>,
    /// Upper case.
    pub(crate) statement_start_after: Vec<String>,
    pub(crate) labels: bool,
    pub(crate) client_commands: Vec<ConsoleCommand>,
    pub(crate) setting_changes: Vec<SettingChange>,
}

// --- the bundle's documents ---

#[derive(Deserialize)]
struct ConditionDoc {
    setting: String,
    value: String,
    effect: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EscapeDoc {
    Plain(String),
    Conditional {
        kind: String,
        when: Option<ConditionDoc>,
    },
}

#[derive(Deserialize)]
struct QuoteDoc {
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    open: String,
    close: String,
    #[serde(default)]
    escape: Vec<EscapeDoc>,
    prefix: Option<String>,
    prefix_pattern: Option<String>,
    #[serde(default)]
    prefix_case_insensitive: bool,
    tag: Option<String>,
    kind: Option<String>,
    continuation: Option<String>,
}

#[derive(Deserialize)]
struct CommentDoc {
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    kind: String,
    open: String,
    close: Option<String>,
    #[serde(default)]
    requires_trailing_whitespace: bool,
    #[serde(default)]
    nestable: bool,
    version_digits: Option<DigitsDoc>,
    version_excluded: Option<ExcludedDoc>,
}

#[derive(Deserialize)]
struct ExcludedDoc {
    since: String,
    until: String,
}

#[derive(Deserialize)]
struct DigitsDoc {
    min: usize,
    max: usize,
}

#[derive(Deserialize)]
struct PatternDoc {
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    pattern: String,
    kind: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IdentifiersDoc {
    quotes: Vec<QuoteDoc>,
    word_pattern: Option<String>,
    digit_names_after: Option<String>,
    preferred_quote: Option<String>,
}

#[derive(Deserialize)]
struct CommandDoc {
    keyword: String,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    count: bool,
}

#[derive(Deserialize)]
struct BlockDoc {
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    begin: Vec<Vec<String>>,
    end: Vec<Vec<String>>,
    #[serde(default)]
    within: Vec<Vec<String>>,
    #[serde(default)]
    at_statement_start: bool,
    #[serde(default)]
    nested_only: bool,
}

#[derive(Deserialize)]
struct GenericOperatorsDoc {
    chars: String,
    #[serde(default)]
    strip_trailing: String,
    #[serde(default)]
    keep_trailing_with: String,
}

#[derive(Deserialize)]
struct ConsoleCommandDoc {
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    forms: Vec<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    word: bool,
    position: String,
    reach: String,
    effect: String,
}

#[derive(Deserialize)]
struct ChangeFormDoc {
    since: Option<String>,
    until: Option<String>,
    kind: String,
    #[serde(default)]
    statement: Vec<String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    assign: Vec<String>,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    session_scopes: Vec<String>,
    #[serde(default)]
    global_scopes: Vec<String>,
    #[serde(default)]
    variable_prefix: String,
    #[serde(default)]
    function: String,
    #[serde(default)]
    argument: usize,
}

#[derive(Deserialize)]
struct SettingChangeDoc {
    setting: String,
    forms: Vec<ChangeFormDoc>,
}

#[derive(Deserialize)]
struct StatementsDoc {
    terminator: String,
    client_delimiter_command: Option<CommandDoc>,
    batch_separator: Option<CommandDoc>,
    #[serde(default)]
    blocks: Vec<BlockDoc>,
    #[serde(default)]
    statement_start_after: Vec<String>,
    #[serde(default)]
    labels: bool,
    #[serde(default)]
    client_commands: Vec<ConsoleCommandDoc>,
}

#[derive(Deserialize)]
pub(crate) struct LexicalDoc {
    #[serde(default)]
    identifiers: IdentifiersDoc,
    extra_whitespace: Option<String>,
    #[serde(default)]
    strings: Vec<QuoteDoc>,
    #[serde(default)]
    comments: Vec<CommentDoc>,
    #[serde(default)]
    numbers: Vec<PatternDoc>,
    #[serde(default)]
    parameters: Vec<PatternDoc>,
    #[serde(default)]
    variables: Vec<PatternDoc>,
    #[serde(default)]
    operators: Vec<String>,
    escape_outside_quotes: Option<String>,
    generic_operators: Option<GenericOperatorsDoc>,
    #[serde(default)]
    setting_changes: Vec<SettingChangeDoc>,
    statements: StatementsDoc,
}

fn regex(pattern: &str, case_insensitive: bool, field: &str) -> Result<Regex> {
    RegexBuilder::new(&format!("^(?:{pattern})"))
        .case_insensitive(case_insensitive)
        .build()
        .map_err(|e| Error::Parse(format!("{field}: {e}")))
}

fn condition(doc: Option<ConditionDoc>, field: &str) -> Result<Option<Condition>> {
    doc.map(|c| {
        let enables = match c.effect.as_str() {
            "enables" => true,
            "disables" => false,
            other => {
                return Err(Error::Parse(format!(
                    "{field}.when.effect: unknown {other:?}"
                )));
            }
        };
        Ok(Condition {
            setting: c.setting,
            value: c.value,
            enables,
        })
    })
    .transpose()
}

fn applies(
    since: Option<String>,
    until: Option<String>,
    when: Option<ConditionDoc>,
    field: &str,
) -> Result<Applies> {
    Ok(Applies {
        range: Range::parse(since.as_deref(), until.as_deref(), field)?,
        when: condition(when, field)?,
    })
}

fn escape_kind(kind: &str, field: &str) -> Result<EscapeKind> {
    match kind {
        "double" => Ok(EscapeKind::Double),
        "backslash" => Ok(EscapeKind::Backslash),
        other => Err(Error::Parse(format!("{field}: unknown escape {other:?}"))),
    }
}

fn quote(doc: QuoteDoc, field: &str) -> Result<Quote> {
    let escapes = doc
        .escape
        .into_iter()
        .map(|e| match e {
            EscapeDoc::Plain(kind) => Ok(Escape {
                kind: escape_kind(&kind, field)?,
                when: None,
            }),
            EscapeDoc::Conditional { kind, when } => Ok(Escape {
                kind: escape_kind(&kind, field)?,
                when: condition(when, field)?,
            }),
        })
        .collect::<Result<Vec<_>>>()?;
    let continuation = match doc.continuation.as_deref() {
        None => false,
        Some("newline") => true,
        Some(other) => {
            return Err(Error::Parse(format!(
                "{field}.continuation: unknown {other:?}"
            )));
        }
    };
    Ok(Quote {
        applies: applies(doc.since, doc.until, doc.when, field)?,
        prefix_pattern: doc
            .prefix_pattern
            .as_deref()
            .map(|p| {
                regex(
                    p,
                    doc.prefix_case_insensitive,
                    &format!("{field}.prefix_pattern"),
                )
            })
            .transpose()?,
        tag: doc
            .tag
            .as_deref()
            .map(|p| regex(p, false, &format!("{field}.tag")))
            .transpose()?,
        open: doc.open,
        close: doc.close,
        escapes,
        prefix: doc.prefix,
        prefix_case_insensitive: doc.prefix_case_insensitive,
        kind: doc.kind,
        continuation,
    })
}

fn pattern(doc: PatternDoc, field: &str) -> Result<Pattern> {
    Ok(Pattern {
        regex: regex(&doc.pattern, false, &format!("{field}.pattern"))?,
        applies: applies(doc.since, doc.until, doc.when, field)?,
        kind: doc.kind,
    })
}

fn upper(seqs: Vec<Vec<String>>) -> Vec<Vec<String>> {
    seqs.into_iter()
        .map(|s| s.into_iter().map(|w| w.to_uppercase()).collect())
        .collect()
}

fn upper_words(words: Vec<String>) -> Vec<String> {
    words.into_iter().map(|w| w.to_uppercase()).collect()
}

fn console_command(doc: ConsoleCommandDoc, field: &str) -> Result<ConsoleCommand> {
    let unknown =
        |what: &str, value: &str| Error::Parse(format!("{field}.{what}: unknown {value:?}"));
    Ok(ConsoleCommand {
        applies: applies(doc.since, doc.until, doc.when, field)?,
        statement_start: match doc.position.as_str() {
            "statement-start" => true,
            "anywhere" => false,
            other => return Err(unknown("position", other)),
        },
        line: match doc.reach.as_str() {
            "line" => true,
            "form" => false,
            other => return Err(unknown("reach", other)),
        },
        effect: match doc.effect.as_str() {
            "ends-statement" => CommandEffect::EndsStatement,
            "discards-statement" => CommandEffect::DiscardsStatement,
            "other" => CommandEffect::Other,
            other => return Err(unknown("effect", other)),
        },
        forms: doc.forms,
        case_insensitive: doc.case_insensitive,
        word: doc.word,
    })
}

fn change_form(doc: ChangeFormDoc, field: &str) -> Result<ChangeForm> {
    let kind = match doc.kind.as_str() {
        "assignment-list" => ChangeKind::AssignmentList,
        "set" => ChangeKind::Set,
        "reset" => ChangeKind::Reset,
        "statement" => ChangeKind::Statement,
        "call" => ChangeKind::Call,
        "option-list" => ChangeKind::OptionList,
        other => return Err(Error::Parse(format!("{field}.kind: unknown {other:?}"))),
    };
    Ok(ChangeForm {
        range: Range::parse(doc.since.as_deref(), doc.until.as_deref(), field)?,
        kind,
        statement: upper_words(doc.statement),
        names: upper_words(doc.names),
        assign: upper_words(doc.assign),
        scopes: upper_words(doc.scopes),
        session_scopes: upper_words(doc.session_scopes),
        global_scopes: upper_words(doc.global_scopes),
        variable_prefix: doc.variable_prefix.to_uppercase(),
        function: doc.function.to_uppercase(),
        argument: doc.argument,
    })
}

fn command(doc: Option<CommandDoc>) -> Option<ClientCommand> {
    doc.map(|c| ClientCommand {
        keyword: c.keyword,
        case_insensitive: c.case_insensitive,
        count: c.count,
    })
}

impl Lexical {
    /// Whitespace as the lexer defines it: Unicode `White_Space` or the dialect's `extra_whitespace`.
    pub(crate) fn is_space(&self, c: char) -> bool {
        c.is_whitespace()
            || self
                .extra_whitespace
                .as_ref()
                .is_some_and(|r| r.is_match(c.encode_utf8(&mut [0; 4])))
    }

    /// An identifier in the preferred quote (README, "Queries and templates").
    pub(crate) fn quote_identifier(
        &self,
        name: &str,
        version: Version,
        settings: &BTreeMap<String, String>,
    ) -> Result<String> {
        let quote = self
            .identifiers
            .iter()
            .find(|q| Some(&q.open) == self.preferred_quote.as_ref() && q.plain(version, settings))
            .ok_or_else(|| {
                Error::InvalidValue(format!(
                    "lexical spec {}: no applicable preferred identifier quote",
                    self.id
                ))
            })?;
        let close = &quote.close;
        let name = if name.contains(close.as_str()) {
            if !quote.escape(EscapeKind::Double, settings) {
                return Err(Error::InvalidValue(format!(
                    "lexical spec {}: {close:?} cannot be written in a quoted identifier",
                    self.id
                )));
            }
            name.replace(close.as_str(), &format!("{close}{close}"))
        } else {
            name.to_owned()
        };
        Ok(format!("{}{name}{close}", quote.open))
    }

    /// A string literal with the plain single-quote rule (README, "Queries and templates").
    pub(crate) fn quote_string(
        &self,
        value: &str,
        version: Version,
        settings: &BTreeMap<String, String>,
    ) -> Result<String> {
        let quote = self
            .strings
            .iter()
            .find(|q| {
                q.kind.as_deref() == Some("string") && q.open == "'" && q.plain(version, settings)
            })
            .ok_or_else(|| {
                Error::InvalidValue(format!(
                    "lexical spec {}: no applicable plain string literal rule",
                    self.id
                ))
            })?;
        let backslash = quote.escape(EscapeKind::Backslash, settings);
        let mut value = if backslash {
            value.replace('\\', "\\\\")
        } else {
            value.to_owned()
        };
        if quote.escape(EscapeKind::Double, settings) {
            value = value.replace('\'', "''");
        } else if backslash {
            value = value.replace('\'', "\\'");
        } else if value.contains('\'') {
            return Err(Error::InvalidValue(format!(
                "lexical spec {}: ' cannot be written in a string literal",
                self.id
            )));
        }
        Ok(format!("'{value}'"))
    }

    pub(crate) fn from_doc(id: &str, doc: LexicalDoc) -> Result<Self> {
        let at = |what: &str| format!("lexical.{id}.{what}");
        let identifiers = doc
            .identifiers
            .quotes
            .into_iter()
            .enumerate()
            .map(|(i, q)| quote(q, &at(&format!("identifiers.quotes[{i}]"))))
            .collect::<Result<Vec<_>>>()?;
        let strings = doc
            .strings
            .into_iter()
            .enumerate()
            .map(|(i, q)| quote(q, &at(&format!("strings[{i}]"))))
            .collect::<Result<Vec<_>>>()?;
        let mut comments = doc
            .comments
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let field = at(&format!("comments[{i}]"));
                let kind = match c.kind.as_str() {
                    "line" => CommentKind::Line,
                    "block" => CommentKind::Block,
                    "executable" => CommentKind::Executable,
                    "hint" => CommentKind::Hint,
                    other => return Err(Error::Parse(format!("{field}.kind: unknown {other:?}"))),
                };
                if kind != CommentKind::Line && c.close.is_none() {
                    return Err(Error::Parse(format!("{field}: no close")));
                }
                Ok(Comment {
                    applies: applies(c.since, c.until, c.when, &field)?,
                    kind,
                    open: c.open,
                    close: c.close,
                    requires_trailing_whitespace: c.requires_trailing_whitespace,
                    nestable: c.nestable,
                    version_digits: c.version_digits.map(|d| (d.min, d.max)),
                    version_excluded: c
                        .version_excluded
                        .map(|x| Range::parse(Some(&x.since), Some(&x.until), &field))
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        // The longest opening first (stable: the spec's order among equal lengths).
        comments.sort_by_key(|c| std::cmp::Reverse(c.open.chars().count()));
        let patterns = |docs: Vec<PatternDoc>, what: &str| {
            docs.into_iter()
                .enumerate()
                .map(|(i, p)| pattern(p, &at(&format!("{what}[{i}]"))))
                .collect::<Result<Vec<_>>>()
        };
        let mut operators = doc.operators;
        operators.sort_by_key(|o| std::cmp::Reverse(o.chars().count()));
        let st = doc.statements;
        let blocks = st
            .blocks
            .into_iter()
            .enumerate()
            .map(|(i, b)| {
                Ok(Block {
                    applies: applies(
                        b.since,
                        b.until,
                        b.when,
                        &at(&format!("statements.blocks[{i}]")),
                    )?,
                    begin: upper(b.begin),
                    end: upper(b.end),
                    within: upper(b.within),
                    at_statement_start: b.at_statement_start,
                    nested_only: b.nested_only,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let client_commands = st
            .client_commands
            .into_iter()
            .enumerate()
            .map(|(i, c)| console_command(c, &at(&format!("statements.client_commands[{i}]"))))
            .collect::<Result<Vec<_>>>()?;
        let setting_changes = doc
            .setting_changes
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let forms = s
                    .forms
                    .into_iter()
                    .enumerate()
                    .map(|(k, f)| change_form(f, &at(&format!("setting_changes[{i}].forms[{k}]"))))
                    .collect::<Result<Vec<_>>>()?;
                Ok(SettingChange {
                    setting: s.setting,
                    forms,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Lexical {
            id: id.to_owned(),
            preferred_quote: doc.identifiers.preferred_quote.clone(),
            digit_names_after: doc
                .identifiers
                .digit_names_after
                .clone()
                .filter(|c| !c.is_empty()),
            word: doc
                .identifiers
                .word_pattern
                .as_deref()
                .map(|p| regex(p, false, &at("identifiers.word_pattern")))
                .transpose()?,
            extra_whitespace: doc
                .extra_whitespace
                .as_deref()
                .map(|p| regex(p, false, &at("extra_whitespace")))
                .transpose()?,
            identifiers,
            strings,
            comments,
            numbers: patterns(doc.numbers, "numbers")?,
            parameters: patterns(doc.parameters, "parameters")?,
            variables: patterns(doc.variables, "variables")?,
            operators,
            generic_operators: doc.generic_operators.map(|g| GenericOperators {
                chars: g.chars,
                strip_trailing: g.strip_trailing,
                keep_trailing_with: g.keep_trailing_with,
            }),
            escape_outside_quotes: match doc.escape_outside_quotes.as_deref() {
                None => false,
                Some("backslash") => true,
                Some(other) => {
                    return Err(Error::Parse(format!(
                        "{}: unknown {other:?}",
                        at("escape_outside_quotes")
                    )));
                }
            },
            terminator: st.terminator,
            delimiter_command: command(st.client_delimiter_command),
            batch_separator: command(st.batch_separator),
            blocks,
            statement_start_after: st
                .statement_start_after
                .into_iter()
                .map(|w| w.to_uppercase())
                .collect(),
            labels: st.labels,
            client_commands,
            setting_changes,
        })
    }
}
