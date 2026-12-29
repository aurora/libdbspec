//! Lexer and statement splitter: database-specs' README, "Lexing and splitting" (reference:
//! `tooling/dbspecs/lexer.py`, `dbspecs show tokens` / `split`). Offsets are byte offsets into the input.
//! Never fails: unterminated quotes and comments run to the end of the input and are marked.

use std::collections::BTreeMap;

use crate::lexical::{
    Block, ChangeForm, ChangeKind, CommandEffect, Comment, CommentKind, ConsoleCommand, EscapeKind,
    Lexical, Pattern, Quote,
};
use crate::version::Version;

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Whitespace,
    /// Line, block and hint comments, and executable comments whose version gate the server does not pass.
    Comment,
    /// The opening of an executable comment whose content is SQL (`/*!80013`).
    ExecutableOpen,
    ExecutableClose,
    String,
    /// A quoted identifier.
    Identifier,
    /// An unquoted identifier or keyword.
    Word,
    Number,
    Parameter,
    Variable,
    Operator,
    Punctuation,
    Terminator,
    /// A client-side command that changes the terminator (`DELIMITER $$`).
    DelimiterCommand,
    /// A client-side batch separator line (`GO`), with the line break before it.
    BatchSeparator,
    /// A command of the vendor's command-line client (`\\G`, `source f.sql`, `.tables`); `sub` is its effect
    /// (`ends-statement`, `discards-statement`, `other`). Never sent to the server.
    ClientCommand,
}

impl TokenKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TokenKind::Whitespace => "whitespace",
            TokenKind::Comment => "comment",
            TokenKind::ExecutableOpen => "executable-open",
            TokenKind::ExecutableClose => "executable-close",
            TokenKind::String => "string",
            TokenKind::Identifier => "identifier",
            TokenKind::Word => "word",
            TokenKind::Number => "number",
            TokenKind::Parameter => "parameter",
            TokenKind::Variable => "variable",
            TokenKind::Operator => "operator",
            TokenKind::Punctuation => "punctuation",
            TokenKind::Terminator => "terminator",
            TokenKind::DelimiterCommand => "delimiter-command",
            TokenKind::BatchSeparator => "batch-separator",
            TokenKind::ClientCommand => "client-command",
        }
    }

    pub(crate) fn trivia(self) -> bool {
        matches!(
            self,
            TokenKind::Whitespace
                | TokenKind::Comment
                | TokenKind::ExecutableOpen
                | TokenKind::ExecutableClose
        )
    }
}

/// A token: `start..end` in the input (bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token<'s> {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    /// String / identifier / comment / number / parameter / variable kind (`national`, `line`, `hex`, ...).
    pub sub: Option<&'s str>,
    /// A quote or comment that reaches the end of the input without its close.
    pub unterminated: bool,
    /// `ExecutableOpen`: the version gate, if the comment has one.
    pub version: Option<Version>,
    /// `DelimiterCommand`: the new terminator.
    pub terminator: Option<String>,
    /// `BatchSeparator`: the repeat count, if given.
    pub count: Option<u64>,
    /// Strings and quoted identifiers: the content with the escapes applied (setting changes read it).
    pub(crate) value: Option<String>,
}

impl<'s> Token<'s> {
    fn new(kind: TokenKind, start: usize, end: usize) -> Self {
        Token {
            kind,
            start,
            end,
            sub: None,
            unterminated: false,
            version: None,
            terminator: None,
            count: None,
            value: None,
        }
    }

    fn sub(mut self, sub: &'s str) -> Self {
        self.sub = Some(sub);
        self
    }
}

/// What a client sends: a statement, or a batch where the dialect has a batch separator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnitKind {
    Statement,
    Batch,
    /// A command of the vendor's command-line client; never sent to the server.
    ClientCommand,
}

impl UnitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UnitKind::Statement => "statement",
            UnitKind::Batch => "batch",
            UnitKind::ClientCommand => "client-command",
        }
    }
}

/// A unit of a split script: `start..end` in the input (bytes), from its first to its last token that is not
/// whitespace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub kind: UnitKind,
    pub start: usize,
    pub end: usize,
    /// Batches: the separator's repeat count, if given.
    pub repeat: Option<u64>,
    /// False only for the last unit, when the script ends inside a block or an unterminated quote or comment.
    pub complete: bool,
    /// The settings this unit changes for the session (`lexical.setting_changes`): run it, read the new value
    /// from the server and split the rest with a profile that has it.
    pub changes_setting: Vec<String>,
    /// The terminator in effect at the unit's start (`$$` after `DELIMITER $$`): to lex or split again from there,
    /// pass it to `split_from` / `highlight_from` (ADR-0005).
    pub terminator: String,
}

/// The index of the last unit that starts at or before `offset` (bytes): the statement under the cursor. `None` if
/// the offset is before the first unit.
pub fn unit_at(units: &[Unit], offset: usize) -> Option<usize> {
    units.iter().rposition(|u| u.start <= offset)
}

/// How to split a script (`Profile::split_with`); the default is what the vendors' command-line clients do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplitOptions<'a> {
    /// The terminator in effect at the start (a unit's `terminator`, ADR-0005); `None` or empty: the dialect's.
    pub terminator: Option<&'a str>,
    /// No terminator inside an open executable comment ends a unit: `/*!50003 CREATE PROCEDURE ... END */` is sent
    /// whole, which the server accepts. Without it the comment is cut at every terminator.
    pub whole_executable_comments: bool,
}

fn first_char(s: &str, i: usize) -> Option<char> {
    s[i..].chars().next()
}

fn next_boundary(s: &str, i: usize) -> usize {
    i + first_char(s, i).map_or(1, char::len_utf8)
}

/// `text` (the first `pattern.chars().count()` characters at `i`) equals `pattern`, optionally ignoring case.
fn starts_with_word(sql: &str, i: usize, pattern: &str, case_insensitive: bool) -> Option<usize> {
    let n = pattern.chars().count();
    let end = sql[i..]
        .char_indices()
        .nth(n)
        .map_or(sql.len(), |(k, _)| i + k);
    if sql[i..end].chars().count() < n {
        return None;
    }
    let text = &sql[i..end];
    let equal = if case_insensitive {
        text.to_uppercase() == pattern.to_uppercase()
    } else {
        text == pattern
    };
    equal.then_some(end)
}

/// The lexer for one server and session.
pub(crate) struct Lexer<'s> {
    lex: &'s Lexical,
    version: Version,
    settings: &'s BTreeMap<String, String>,
    quotes: Vec<(TokenKind, &'s Quote)>,
    comments: Vec<&'s Comment>,
    numbers: Vec<&'s Pattern>,
    variables: Vec<&'s Pattern>,
    parameters: Vec<&'s Pattern>,
    client_commands: Vec<&'s ConsoleCommand>,
}

/// What the token loop tracks between tokens.
struct LoopState {
    /// No significant token since the last statement boundary.
    statement_start: bool,
    /// Batch dialects: no significant token since the last batch separator.
    batch_start: bool,
}

impl LoopState {
    fn emit<'s>(&mut self, tok: Token<'s>, out: &mut Vec<Token<'s>>) {
        match tok.kind {
            TokenKind::BatchSeparator => self.batch_start = true,
            TokenKind::ClientCommand => {}
            k if !k.trivia() => self.batch_start = false,
            _ => {}
        }
        match tok.kind {
            TokenKind::Terminator | TokenKind::DelimiterCommand | TokenKind::BatchSeparator => {
                self.statement_start = true
            }
            TokenKind::ClientCommand => {
                if tok.sub != Some(CommandEffect::Other.as_str()) {
                    self.statement_start = true;
                }
            }
            k if !k.trivia() => self.statement_start = false,
            _ => {}
        }
        out.push(tok);
    }
}

impl<'s> Lexer<'s> {
    pub(crate) fn new(
        lex: &'s Lexical,
        version: Version,
        settings: &'s BTreeMap<String, String>,
    ) -> Self {
        let ok = |a: &crate::lexical::Applies| a.to(version, settings);
        let all: Vec<(TokenKind, &Quote)> = lex
            .identifiers
            .iter()
            .filter(|q| ok(&q.applies))
            .map(|q| (TokenKind::Identifier, q))
            .chain(
                lex.strings
                    .iter()
                    .filter(|q| ok(&q.applies))
                    .map(|q| (TokenKind::String, q)),
            )
            .collect();
        let prefixed = |q: &Quote| q.prefix.is_some() || q.prefix_pattern.is_some();
        let mut quotes: Vec<_> = all.iter().copied().filter(|(_, q)| prefixed(q)).collect();
        quotes.extend(
            all.iter()
                .copied()
                .filter(|(_, q)| !prefixed(q) && q.tag.is_some()),
        );
        let mut plain: Vec<_> = all
            .iter()
            .copied()
            .filter(|(_, q)| !prefixed(q) && q.tag.is_none())
            .collect();
        plain.sort_by_key(|(_, q)| std::cmp::Reverse(q.open.chars().count()));
        quotes.extend(plain);
        Lexer {
            lex,
            version,
            settings,
            quotes,
            comments: lex.comments.iter().filter(|c| ok(&c.applies)).collect(),
            numbers: lex.numbers.iter().filter(|p| ok(&p.applies)).collect(),
            variables: lex.variables.iter().filter(|p| ok(&p.applies)).collect(),
            parameters: lex.parameters.iter().filter(|p| ok(&p.applies)).collect(),
            client_commands: lex
                .client_commands
                .iter()
                .filter(|c| ok(&c.applies))
                .collect(),
        }
    }

    fn escapes(&self, q: &Quote) -> (bool, bool) {
        (
            q.escape(EscapeKind::Double, self.settings),
            q.escape(EscapeKind::Backslash, self.settings),
        )
    }

    /// From just after the opening delimiter: (end, unterminated), the content with escapes applied added to
    /// `value`.
    fn read_quoted(&self, sql: &str, mut j: usize, q: &Quote, value: &mut String) -> (usize, bool) {
        let (double, backslash) = self.escapes(q);
        let close = q.close.as_str();
        while j < sql.len() {
            if backslash && sql[j..].starts_with('\\') && j + 1 < sql.len() {
                let after = next_boundary(sql, j + 1);
                value.push_str(&sql[j + 1..after]);
                j = after;
                continue;
            }
            if sql[j..].starts_with(close) {
                if double && sql[j + close.len()..].starts_with(close) {
                    value.push_str(close);
                    j += 2 * close.len();
                    continue;
                }
                return (j + close.len(), false);
            }
            let next = next_boundary(sql, j);
            value.push_str(&sql[j..next]);
            j = next;
        }
        (sql.len(), true)
    }

    fn quote(&self, sql: &str, i: usize) -> Option<Token<'s>> {
        for &(kind, q) in &self.quotes {
            let mut j = i;
            if let Some(p) = &q.prefix {
                match starts_with_word(sql, i, p, q.prefix_case_insensitive) {
                    Some(end) => j = end,
                    None => continue,
                }
            } else if let Some(p) = &q.prefix_pattern {
                match p.find(&sql[i..]) {
                    Some(m) => j = i + m.end(),
                    None => continue,
                }
            }
            if !sql[j..].starts_with(q.open.as_str()) {
                continue;
            }
            let sub = q.kind.as_deref().unwrap_or(if kind == TokenKind::String {
                "string"
            } else {
                "quoted"
            });
            if let Some(tag) = &q.tag {
                let after_open = j + q.open.len();
                let after = after_open + tag.find(&sql[after_open..]).map_or(0, |m| m.end());
                if !sql[after..].starts_with(q.close.as_str()) {
                    continue;
                }
                let delim = &sql[j..after + q.close.len()];
                let body = after + q.close.len();
                let mut tok = Token::new(kind, i, sql.len()).sub(sub);
                match sql[body..].find(delim) {
                    Some(k) => {
                        tok.end = body + k + delim.len();
                        tok.value = Some(sql[body..body + k].to_owned());
                    }
                    None => {
                        tok.unterminated = true;
                        tok.value = Some(sql[body..].to_owned());
                    }
                }
                return Some(tok);
            }
            let mut value = String::new();
            let (mut end, mut unterminated) =
                self.read_quoted(sql, j + q.open.len(), q, &mut value);
            while q.continuation && !unterminated {
                let k = sql[end..]
                    .char_indices()
                    .find(|&(_, c)| !self.lex.is_space(c))
                    .map_or(sql.len(), |(k, _)| end + k);
                if !sql[end..k].contains('\n') || !sql[k..].starts_with(q.open.as_str()) {
                    break;
                }
                (end, unterminated) = self.read_quoted(sql, k + q.open.len(), q, &mut value);
            }
            let mut tok = Token::new(kind, i, end).sub(sub);
            tok.unterminated = unterminated;
            tok.value = Some(value);
            return Some(tok);
        }
        None
    }

    fn comment(&self, sql: &str, i: usize, in_executable: bool) -> Option<Token<'s>> {
        for &c in &self.comments {
            if !sql[i..].starts_with(c.open.as_str()) {
                continue;
            }
            let mut j = i + c.open.len();
            if c.requires_trailing_whitespace
                && let Some(next) = first_char(sql, j)
                && !(self.lex.is_space(next) || (next as u32) < 32)
            {
                continue;
            }
            if c.kind == CommentKind::Line {
                let end = sql[j..].find('\n').map_or(sql.len(), |k| j + k);
                return Some(Token::new(TokenKind::Comment, i, end).sub("line"));
            }
            if c.kind == CommentKind::Executable {
                if in_executable {
                    continue;
                }
                let mut version = None;
                if let Some((min, max)) = c.version_digits {
                    let run = sql[j..]
                        .bytes()
                        .take_while(u8::is_ascii_digit)
                        .count()
                        .min(max);
                    if run >= min {
                        let digits = &sql[j..j + run];
                        let num = |s: &str| s.parse::<u32>().ok();
                        if let (Some(major), Some(minor), Some(patch)) = (
                            num(&digits[..run - 4]),
                            num(&digits[run - 4..run - 2]),
                            num(&digits[run - 2..]),
                        ) {
                            version = Some(Version::new(major, minor, patch));
                            j += run;
                        }
                    }
                }
                let excluded = |v| c.version_excluded.as_ref().is_some_and(|r| r.contains(v));
                if version.is_none_or(|v| self.version >= v && !excluded(v)) {
                    let mut tok = Token::new(TokenKind::ExecutableOpen, i, j).sub("executable");
                    tok.version = version;
                    return Some(tok);
                }
            }
            let close = c.close.as_deref().expect("checked at load");
            let (mut depth, mut k) = (1usize, j);
            while k < sql.len() {
                if c.nestable && sql[k..].starts_with(c.open.as_str()) {
                    depth += 1;
                    k += c.open.len();
                } else if sql[k..].starts_with(close) {
                    depth -= 1;
                    k += close.len();
                    if depth == 0 {
                        return Some(Token::new(TokenKind::Comment, i, k).sub(c.kind.as_str()));
                    }
                } else {
                    k = next_boundary(sql, k);
                }
            }
            let mut tok = Token::new(TokenKind::Comment, i, sql.len()).sub(c.kind.as_str());
            tok.unterminated = true;
            return Some(tok);
        }
        None
    }

    /// The word at `i`.
    fn word(&self, sql: &str, i: usize) -> Option<Token<'s>> {
        let m = self.lex.word.as_ref()?.find(&sql[i..])?;
        (m.end() > 0).then(|| Token::new(TokenKind::Word, i, i + m.end()))
    }

    /// Numbers, variables, parameters, words: the longest match; on a tie in this order.
    fn candidate(&self, sql: &str, i: usize) -> Option<Token<'s>> {
        let mut best: Option<Token<'s>> = None;
        let candidates = self
            .numbers
            .iter()
            .map(|p| (TokenKind::Number, &p.regex, Some(p.kind.as_str())))
            .chain(
                self.variables
                    .iter()
                    .map(|p| (TokenKind::Variable, &p.regex, Some(p.kind.as_str()))),
            )
            .chain(
                self.parameters
                    .iter()
                    .map(|p| (TokenKind::Parameter, &p.regex, Some(p.kind.as_str()))),
            )
            .chain(self.lex.word.iter().map(|r| (TokenKind::Word, r, None)));
        for (kind, regex, sub) in candidates {
            if let Some(m) = regex.find(&sql[i..])
                && m.end() > 0
                && best.as_ref().is_none_or(|b| i + m.end() > b.end)
            {
                let mut tok = Token::new(kind, i, i + m.end());
                tok.sub = sub;
                best = Some(tok);
            }
        }
        best
    }

    /// The batch separator line starting at `k` (the start of the input or just after a line break): its end.
    fn separator_at(&self, sql: &str, k: usize) -> Option<(usize, Option<u64>)> {
        let sep = self.lex.batch_separator.as_ref()?;
        let spaces = |mut j: usize| {
            while sql[j..].starts_with([' ', '\t']) {
                j += 1;
            }
            j
        };
        let j = starts_with_word(sql, spaces(k), &sep.keyword, sep.case_insensitive)?;
        let line_end = |j: usize| {
            sql[j..].is_empty() || sql[j..].starts_with('\n') || sql[j..].starts_with("\r\n")
        };
        let after = spaces(j);
        if sep.count && after > j {
            let digits = sql[after..].bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 {
                let end = spaces(after + digits);
                if line_end(end) {
                    return Some((end, sql[after..after + digits].parse().ok()));
                }
            }
        }
        line_end(after).then_some((after, None))
    }

    fn line_start(&self, sql: &str, i: usize) -> bool {
        let line = sql[..i].rfind('\n').map_or(0, |k| k + 1);
        sql[line..i].chars().all(|c| self.lex.is_space(c))
    }

    /// A command of the vendor's command-line client at `i` (`statements.client_commands`): the longest form.
    fn client_command(&self, sql: &str, i: usize, at_start: bool) -> Option<Token<'s>> {
        let mut best: Option<(&'s ConsoleCommand, usize, usize)> = None; // command, form length (chars), form end
        for &c in &self.client_commands {
            if c.statement_start && !(at_start && self.line_start(sql, i)) {
                continue;
            }
            for form in &c.forms {
                let Some(end) = starts_with_word(sql, i, form, c.case_insensitive) else {
                    continue;
                };
                if c.word
                    && first_char(sql, end).is_some_and(|a| !(self.lex.is_space(a) || a == ';'))
                {
                    continue;
                }
                let len = form.chars().count();
                if best.is_none_or(|(_, l, _)| len > l) {
                    best = Some((c, len, end));
                }
            }
        }
        let (c, _, form_end) = best?;
        let mut end = form_end;
        if c.line {
            end = sql[form_end..]
                .find('\n')
                .map_or(sql.len(), |k| form_end + k);
            while end > form_end && matches!(sql.as_bytes()[end - 1], b'\r' | b' ' | b'\t') {
                end -= 1;
            }
        }
        Some(Token::new(TokenKind::ClientCommand, i, end).sub(c.effect.as_str()))
    }

    /// Length in bytes of the operator `generic_operators` reads at `i`, else 0 (README, "Lexing and splitting").
    fn generic_operator(&self, sql: &str, i: usize) -> usize {
        let Some(g) = &self.lex.generic_operators else {
            return 0;
        };
        let in_chars = |c: char| g.chars.contains(c);
        if !first_char(sql, i).is_some_and(in_chars) {
            return 0;
        }
        let mut j = next_boundary(sql, i);
        while let Some(c) = first_char(sql, j) {
            if !in_chars(c)
                || self
                    .comments
                    .iter()
                    .any(|m| sql[j..].starts_with(m.open.as_str()))
            {
                break;
            }
            j += c.len_utf8();
        }
        if !sql[i..j].chars().any(|c| g.keep_trailing_with.contains(c)) {
            while let Some(last) = sql[i..j].chars().last() {
                if sql[i..j].chars().count() <= 1 || !g.strip_trailing.contains(last) {
                    break;
                }
                j -= last.len_utf8();
            }
        }
        j - i
    }

    fn delimiter_command(&self, sql: &str, i: usize) -> Option<Token<'s>> {
        let cmd = self.lex.delimiter_command.as_ref()?;
        if !self.line_start(sql, i) {
            return None;
        }
        let j = starts_with_word(sql, i, &cmd.keyword, cmd.case_insensitive)?;
        let start = j + sql[j..]
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        if start == j {
            return None;
        }
        let k = sql[start..]
            .char_indices()
            .find(|&(_, c)| self.lex.is_space(c))
            .map_or(sql.len(), |(k, _)| start + k);
        if k == start {
            return None;
        }
        let mut end = sql[k..].find('\n').map_or(sql.len(), |e| k + e);
        while end > k && sql.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        let mut tok = Token::new(TokenKind::DelimiterCommand, i, end);
        tok.terminator = Some(sql[start..k].to_owned());
        Some(tok)
    }

    /// The tokens; `terminator`: the one in effect at the start (a client lexing again from a unit's start after a
    /// `DELIMITER` command), else the dialect's.
    pub(crate) fn tokens(&self, sql: &str, terminator: Option<&str>) -> Vec<Token<'s>> {
        let mut out: Vec<Token<'s>> = Vec::new();
        let mut i = 0;
        let mut terminator = self.initial_terminator(terminator);
        let mut executable: Option<(usize, &'s str)> = None; // index of the open token, its close
        let mut state = LoopState {
            statement_start: true,
            batch_start: true,
        };
        let batch = self.lex.batch_separator.is_some();
        // Where `digit_names_after` makes a name start, also where a number matches (`t.1b`, `t.1`).
        let mut name_at: Option<usize> = None;

        while i < sql.len() {
            let ch = first_char(sql, i).expect("i < len");
            if batch && executable.is_none() && (i == 0 || ch == '\r' || ch == '\n') {
                let k = if sql[i..].starts_with("\r\n") {
                    i + 2
                } else if ch == '\n' {
                    i + 1
                } else {
                    i
                };
                if let Some((end, count)) = self.separator_at(sql, k) {
                    let mut tok = Token::new(TokenKind::BatchSeparator, i, end);
                    tok.count = count;
                    state.emit(tok, &mut out);
                    i = end;
                    continue;
                }
            }
            if let Some((_, close)) = executable
                && sql[i..].starts_with(close)
            {
                state.emit(
                    Token::new(TokenKind::ExecutableClose, i, i + close.len()).sub("executable"),
                    &mut out,
                );
                executable = None;
                i += close.len();
                continue;
            }
            if self.lex.is_space(ch) {
                let mut j = i + ch.len_utf8();
                while let Some(c) = first_char(sql, j) {
                    if !self.lex.is_space(c) {
                        break;
                    }
                    if batch && executable.is_none() && (c == '\r' || c == '\n') {
                        let k = if sql[j..].starts_with("\r\n") {
                            j + 2
                        } else {
                            j + 1
                        };
                        if self.separator_at(sql, k).is_some() {
                            break;
                        }
                    }
                    j += c.len_utf8();
                }
                state.emit(Token::new(TokenKind::Whitespace, i, j), &mut out);
                i = j;
                continue;
            }
            if state.statement_start
                && executable.is_none()
                && let Some(tok) = self.delimiter_command(sql, i)
            {
                terminator = tok.terminator.clone().expect("set");
                i = tok.end;
                state.emit(tok, &mut out);
                continue;
            }
            if !terminator.is_empty() && sql[i..].starts_with(terminator.as_str()) {
                state.emit(
                    Token::new(TokenKind::Terminator, i, i + terminator.len()),
                    &mut out,
                );
                i += terminator.len();
                continue;
            }
            if let Some(tok) = self.comment(sql, i, executable.is_some()) {
                if tok.kind == TokenKind::ExecutableOpen {
                    let close = self
                        .comments
                        .iter()
                        .find(|c| {
                            c.kind == CommentKind::Executable
                                && sql[i..].starts_with(c.open.as_str())
                        })
                        .and_then(|c| c.close.as_deref())
                        .expect("an executable comment opened here");
                    executable = Some((out.len(), close));
                }
                i = tok.end;
                state.emit(tok, &mut out);
                continue;
            }
            if let Some(tok) = self.quote(sql, i) {
                i = tok.end;
                state.emit(tok, &mut out);
                continue;
            }
            if !self.client_commands.is_empty() && executable.is_none() {
                let at_start = if batch {
                    state.batch_start
                } else {
                    state.statement_start
                };
                if let Some(tok) = self.client_command(sql, i, at_start) {
                    i = tok.end;
                    state.emit(tok, &mut out);
                    continue;
                }
            }
            if self.lex.escape_outside_quotes && ch == '\\' && i + 1 < sql.len() {
                let second = i + 1;
                let after = next_boundary(sql, second);
                state.emit(Token::new(TokenKind::Punctuation, i, second), &mut out);
                state.emit(Token::new(TokenKind::Punctuation, second, after), &mut out);
                i = after;
                continue;
            }
            if let Some(dot) = self.lex.digit_names_after.as_deref()
                && sql[i..].starts_with(dot)
                && out
                    .last()
                    .is_some_and(|t| t.kind == TokenKind::Word && t.end == i)
                && self.word(sql, i + dot.len()).is_some()
            {
                let end = i + dot.len();
                state.emit(Token::new(TokenKind::Punctuation, i, end), &mut out);
                i = end;
                name_at = Some(i);
                continue;
            }
            let candidate = |sql: &str| {
                if name_at == Some(i) {
                    self.word(sql, i)
                } else {
                    self.candidate(sql, i)
                }
            };
            let mut tok = candidate(sql).or_else(|| {
                let op = self
                    .lex
                    .operators
                    .iter()
                    .find(|o| sql[i..].starts_with(o.as_str()));
                let run = self.generic_operator(sql, i);
                if run > 0 && op.is_none_or(|o| sql[i..i + run].chars().count() > o.chars().count())
                {
                    Some(Token::new(TokenKind::Operator, i, i + run))
                } else {
                    op.map(|o| Token::new(TokenKind::Operator, i, i + o.len()))
                }
            });
            if let Some(t) = tok.take() {
                // The terminator ends a word, number or operator where it starts (DELIMITER $$: END$$).
                let from = next_boundary(sql, i);
                let cut = (!terminator.is_empty() && from <= t.end)
                    .then(|| sql[from..t.end].find(terminator.as_str()).map(|k| from + k))
                    .flatten();
                let t = match cut {
                    Some(cut) => candidate(&sql[..cut]).unwrap_or_else(|| {
                        let kind = if t.kind == TokenKind::Operator {
                            TokenKind::Operator
                        } else {
                            TokenKind::Punctuation
                        };
                        Token::new(kind, i, cut)
                    }),
                    None => t,
                };
                i = t.end;
                state.emit(t, &mut out);
                continue;
            }
            let end = i + ch.len_utf8();
            state.emit(Token::new(TokenKind::Punctuation, i, end), &mut out);
            i = end;
        }
        if let Some((open, _)) = executable {
            out[open].unterminated = true;
        }
        out
    }

    fn initial_terminator(&self, terminator: Option<&str>) -> String {
        terminator
            .filter(|t| !t.is_empty())
            .map_or_else(|| self.lex.terminator.clone(), str::to_owned)
    }

    /// The units a client sends: statements, or batches where the dialect has a batch separator.
    pub(crate) fn split(&self, sql: &str, options: SplitOptions<'_>) -> Vec<Unit> {
        let tokens = self.tokens(sql, options.terminator);
        let mut splitter = Splitter::new(
            self,
            sql,
            &tokens,
            self.initial_terminator(options.terminator),
        );
        splitter.whole_executable_comments = options.whole_executable_comments;
        splitter.run()
    }
}

struct Open<'s> {
    block: &'s Block,
    statement_block: bool,
}

struct Splitter<'a, 's> {
    lex: &'s Lexical,
    sql: &'a str,
    tokens: &'a [Token<'s>],
    /// Indices into `tokens` of the tokens that are not trivia.
    sig: Vec<usize>,
    blocks: Vec<&'s Block>,
    batches: bool,
    version: Version,
    /// The terminator in effect at the start.
    terminator: String,
    whole_executable_comments: bool,
}

impl<'a, 's> Splitter<'a, 's> {
    fn new(lexer: &Lexer<'s>, sql: &'a str, tokens: &'a [Token<'s>], terminator: String) -> Self {
        let batches = lexer.lex.batch_separator.is_some();
        let blocks = if batches {
            Vec::new()
        } else {
            lexer
                .lex
                .blocks
                .iter()
                .filter(|b| b.applies.to(lexer.version, lexer.settings))
                .collect()
        };
        Splitter {
            lex: lexer.lex,
            sql,
            tokens,
            sig: (0..tokens.len())
                .filter(|&k| !tokens[k].kind.trivia())
                .collect(),
            blocks,
            batches,
            version: lexer.version,
            terminator,
            whole_executable_comments: false,
        }
    }

    fn upper(&self, t: &Token<'_>) -> String {
        self.sql[t.start..t.end].to_uppercase()
    }

    /// The significant tokens from position `k` (in `sig`) are the words of `seq`.
    fn seq_at(&self, k: usize, seq: &[String]) -> bool {
        k + seq.len() <= self.sig.len()
            && seq.iter().enumerate().all(|(x, w)| {
                let t = &self.tokens[self.sig[k + x]];
                t.kind == TokenKind::Word && self.upper(t) == *w
            })
    }

    fn run(&self) -> Vec<Unit> {
        let kind = if self.batches {
            UnitKind::Batch
        } else {
            UnitKind::Statement
        };
        let mut units = Vec::new();
        let mut current: Vec<usize> = Vec::new();
        let mut stack: Vec<Open<'s>> = Vec::new();
        let mut words: Vec<String> = Vec::new();
        let mut statement_start = true;
        let mut skip = 0usize;
        let mut in_executable = false; // only tracked with whole_executable_comments
        let mut sig_pos = 0usize; // position in `sig` of the next significant token
        let mut terminator = self.terminator.clone(); // in effect now
        let mut unit_terminator = terminator.clone(); // in effect at the collected unit's start

        // The collected unit, if it has a body; `last`: the end of the input (a unit left open is incomplete).
        let flush = |current: &mut Vec<usize>,
                     open: bool,
                     repeat: Option<u64>,
                     last: bool,
                     terminator: &str,
                     units: &mut Vec<Unit>| {
            let body = current.iter().any(|&k| !self.tokens[k].kind.trivia());
            if body {
                let kept: Vec<usize> = current
                    .iter()
                    .copied()
                    .filter(|&k| self.tokens[k].kind != TokenKind::Whitespace)
                    .collect();
                let complete =
                    !(last && (open || current.iter().any(|&k| self.tokens[k].unterminated)));
                units.push(Unit {
                    kind,
                    start: self.tokens[kept[0]].start,
                    end: self.tokens[*kept.last().expect("body")].end,
                    repeat,
                    complete,
                    changes_setting: self.setting_changes(current),
                    terminator: terminator.to_owned(),
                });
            }
            current.clear();
        };

        for (idx, t) in self.tokens.iter().enumerate() {
            let significant = !t.kind.trivia();
            let k = sig_pos;
            if significant {
                sig_pos += 1;
            }
            if t.kind == TokenKind::ClientCommand {
                if t.sub == Some(CommandEffect::DiscardsStatement.as_str()) {
                    current.clear();
                } else {
                    flush(
                        &mut current,
                        !stack.is_empty(),
                        None,
                        false,
                        &unit_terminator,
                        &mut units,
                    );
                }
                units.push(Unit {
                    kind: UnitKind::ClientCommand,
                    start: t.start,
                    end: t.end,
                    repeat: None,
                    complete: true,
                    changes_setting: Vec::new(),
                    terminator: terminator.clone(),
                });
                stack.clear();
                words.clear();
                statement_start = true;
                continue;
            }
            match t.kind {
                TokenKind::ExecutableOpen => in_executable = self.whole_executable_comments,
                TokenKind::ExecutableClose => in_executable = false,
                _ => {}
            }
            let boundary = match t.kind {
                TokenKind::BatchSeparator => Some(t.count),
                TokenKind::DelimiterCommand => Some(None),
                TokenKind::Terminator if !self.batches && stack.is_empty() && !in_executable => {
                    Some(None)
                }
                _ => None,
            };
            if let Some(repeat) = boundary {
                flush(
                    &mut current,
                    !stack.is_empty(),
                    repeat,
                    false,
                    &unit_terminator,
                    &mut units,
                );
                if let Some(new) = &t.terminator {
                    terminator = new.clone();
                }
                stack.clear();
                words.clear();
                statement_start = true;
                continue;
            }
            if current.is_empty() {
                unit_terminator = terminator.clone();
            }
            current.push(idx);
            if !significant || self.batches {
                continue;
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if t.kind == TokenKind::Word && words.len() < 8 {
                words.push(self.upper(t));
            }
            let text = &self.sql[t.start..t.end];
            if t.kind == TokenKind::Terminator
                || (t.kind == TokenKind::Punctuation && text == self.lex.terminator)
            {
                statement_start = stack.last().is_some_and(|o| o.statement_block);
                continue;
            }
            if t.kind != TokenKind::Word {
                statement_start = false;
                continue;
            }
            if let Some(open) = stack.last() {
                let mut ends: Vec<&Vec<String>> = open.block.end.iter().collect();
                ends.sort_by_key(|e| std::cmp::Reverse(e.len()));
                if let Some(seq) = ends.into_iter().find(|e| self.seq_at(k, e)) {
                    stack.pop();
                    skip = seq.len() - 1;
                    statement_start = false;
                    continue;
                }
            }
            let mut opened: Option<(&'s Block, usize)> = None;
            for &block in &self.blocks {
                if block.at_statement_start && !statement_start {
                    continue;
                }
                if block.nested_only && stack.is_empty() {
                    continue;
                }
                if !block.within.is_empty()
                    && !block
                        .within
                        .iter()
                        .any(|w| words.len() >= w.len() && words[..w.len()] == w[..])
                {
                    continue;
                }
                for seq in &block.begin {
                    if self.seq_at(k, seq) && opened.is_none_or(|(_, len)| seq.len() > len) {
                        opened = Some((block, seq.len()));
                    }
                }
            }
            if let Some((block, len)) = opened {
                stack.push(Open {
                    block,
                    statement_block: statement_start,
                });
                skip = len - 1;
                statement_start = stack.last().expect("pushed").statement_block;
                continue;
            }
            if self.lex.labels && statement_start && k + 1 < self.sig.len() {
                let next = &self.tokens[self.sig[k + 1]];
                if next.kind == TokenKind::Punctuation && &self.sql[next.start..next.end] == ":" {
                    skip = 1;
                    continue;
                }
            }
            let word = self.upper(t);
            statement_start = stack.last().is_some_and(|o| o.statement_block)
                && self.lex.statement_start_after.contains(&word);
        }
        flush(
            &mut current,
            !stack.is_empty(),
            None,
            true,
            &unit_terminator,
            &mut units,
        );
        units
    }

    /// The settings of `lexical.setting_changes` that the unit of these tokens changes for the session (README,
    /// "Setting changes"). The value is never evaluated.
    fn setting_changes(&self, unit: &[usize]) -> Vec<String> {
        let sig: Vec<&Token<'s>> = unit
            .iter()
            .map(|&k| &self.tokens[k])
            .filter(|t| !t.kind.trivia())
            .collect();
        if sig.is_empty() || self.lex.setting_changes.is_empty() {
            return Vec::new();
        }
        let texts: Vec<&str> = sig.iter().map(|t| &self.sql[t.start..t.end]).collect();
        let up: Vec<String> = texts.iter().map(|t| t.to_uppercase()).collect();
        self.lex
            .setting_changes
            .iter()
            .filter(|change| {
                change
                    .forms
                    .iter()
                    .any(|f| f.range.contains(self.version) && form_matches(f, &sig, &texts, &up))
            })
            .map(|change| change.setting.clone())
            .collect()
    }
}

/// `up[at..]` starts with the words of `seq` (upper case).
fn starts(up: &[String], seq: &[String], at: usize) -> bool {
    at + seq.len() <= up.len() && up[at..at + seq.len()] == *seq
}

fn form_matches(form: &ChangeForm, sig: &[&Token<'_>], texts: &[&str], up: &[String]) -> bool {
    let has = |list: &[String], x: &str| list.iter().any(|n| n == x);
    let stmt = &form.statement;
    match form.kind {
        ChangeKind::Statement => starts(up, stmt, 0),
        ChangeKind::Reset => {
            starts(up, stmt, 0) && up.len() == stmt.len() + 1 && has(&form.names, &up[up.len() - 1])
        }
        ChangeKind::Set => {
            if !starts(up, stmt, 0) {
                return false;
            }
            let mut k = stmt.len();
            if k < up.len() && has(&form.scopes, &up[k]) {
                k += 1;
            }
            k + 1 < up.len() && has(&form.names, &up[k]) && has(&form.assign, &up[k + 1])
        }
        ChangeKind::Call => {
            for k in 0..up.len().saturating_sub(2) {
                if up[k] != form.function || texts[k + 1] != "(" {
                    continue;
                }
                let (mut depth, mut n, mut j) = (0usize, 1usize, k + 2);
                while j < up.len() {
                    if texts[j] == "(" {
                        depth += 1;
                    } else if texts[j] == ")" {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    } else if texts[j] == "," && depth == 0 {
                        n += 1;
                    } else if n == form.argument
                        && depth == 0
                        && sig[j].kind == TokenKind::String
                        && has(
                            &form.names,
                            &sig[j].value.as_deref().unwrap_or("").to_uppercase(),
                        )
                    {
                        return true;
                    }
                    j += 1;
                }
            }
            false
        }
        ChangeKind::OptionList => {
            for k in 0..up.len() {
                if !starts(up, stmt, k) {
                    continue;
                }
                let mut j = k + stmt.len();
                while j < up.len() {
                    if has(&form.names, &up[j]) {
                        return true;
                    }
                    if j + 1 < up.len() && texts[j + 1] == "," {
                        j += 2;
                        continue;
                    }
                    break;
                }
            }
            false
        }
        ChangeKind::AssignmentList => {
            if !starts(up, stmt, 0) {
                return false;
            }
            let session = |x: &str| has(&form.session_scopes, x);
            let scope_word = |x: &str| session(x) || has(&form.global_scopes, x);
            let prefix = form.variable_prefix.as_str();
            let mut carried_session = true;
            let (mut k, mut depth, mut at_target) = (stmt.len(), 0i64, true);
            while k < up.len() {
                let mut x = up[k].clone();
                if texts[k] == "(" {
                    depth += 1;
                } else if texts[k] == ")" {
                    depth -= 1;
                } else if texts[k] == "," && depth == 0 {
                    at_target = true;
                    k += 1;
                    continue;
                }
                if at_target && depth == 0 {
                    at_target = false;
                    if scope_word(&x) {
                        carried_session = session(&x);
                        k += 1;
                        x = up.get(k).cloned().unwrap_or_default();
                    }
                    let (mut is_session, mut name, mut next) = (carried_session, x.clone(), k + 1);
                    if !prefix.is_empty() && x.starts_with(prefix) {
                        let rest = &x[prefix.len()..];
                        match rest.split_once('.') {
                            Some((word, after)) if scope_word(word) => {
                                is_session = session(word);
                                name = after.to_owned();
                            }
                            _ if scope_word(rest) && k + 2 < up.len() && texts[k + 1] == "." => {
                                is_session = session(rest);
                                name = up[k + 2].clone();
                                next = k + 3;
                            }
                            _ => {
                                is_session = true;
                                name = rest.to_owned();
                            }
                        }
                    }
                    if is_session
                        && has(&form.names, &name)
                        && next < up.len()
                        && has(&form.assign, &up[next])
                    {
                        return true;
                    }
                }
                k += 1;
            }
            false
        }
    }
}
