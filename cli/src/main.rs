//! `dbspec-cli`: what libdbspec answers from a database-specs bundle, as text for people or JSON for scripts.
//!
//! The commands and flags follow `dbspecs show` (database-specs' reference), so the two can be compared: that
//! tool shows the facts as database-specs resolves them, this one what the library makes of the bundle it is
//! given. Like the library it holds no engine knowledge; everything comes from the bundle.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

use dbspec::{
    DetectionQuery, Error, KeywordStatus, Profile, ServerError, Specs, SplitOptions, UnitKind,
    Version,
};
use serde_json::{Value, json};

const USAGE: &str = "\
usage: dbspec-cli COMMAND [ID] [options]

commands:
  info                        the bundle: path, format_version, what it holds
  list [KIND]                 ids and titles (engine, protocol, capability, query, operation; all without KIND)
  profile                     a server at a glance: capabilities and keyword list (-e, -v)
  capability ID               a capability's status for a server, with notes (-e, -v)
  keywords [WORD]             the keyword list for a server, or what WORD is (-e, -v)
  tokens                      the tokens of --sql / --file (-e, -v, --setting)
  split                       the statements (or batches) of --sql / --file a client sends (-e, -v, --setting);
                              --param whole_executable_comments=true: do not cut inside /*! ... */
  statement                   the class and facts of every statement of --sql / --file (rows, writes, transaction)
  errors                      a server error, given with --param code=, message=, position=, line=, severity=: its
                              class and name; with --sql / --file: where in that statement it is
  complete                    what fits at the cursor, written as | in --sql / --file (another marker: --param
                              cursor=TEXT)
  functions [NAME]            the built-in functions, or one with its signatures (-e, -v)
  types                       the data types and their spellings (-e, -v)
  highlight                   the class of every token of --sql / --file, context rules applied (-e, -v, --setting)
  query ID                    a query contract and the variant for a server (-e, -v); --param: the SQL with
                              inline parameters and its placeholders; --rows FILE: raw rows transformed
  operation ID                an operation's implementation for a server (-e, -v); --param: the statements
  detect PROTOCOL             the queries detection needs; with --answer: the detected engine and version

options:
  --bundle FILE               the bundle (default: $DBSPEC_BUNDLE, else db-specs.json next to this program)
  -e, --engine ENGINE         engine id (`list engine`)
  -v, --version VERSION       server version: 8, 8.0 or 8.0.36
  --sql TEXT                  input text
  --file FILE                 input from a file (- for standard input)
  --setting NAME=VALUE        a session setting (sql_mode=ANSI_QUOTES); repeatable
  --param NAME=VALUE          a query or operation parameter; repeatable
  --rows FILE                 query: raw rows, a JSON list of objects (values text or null)
  --answer TEXT               detect: the answer to the next query in the listed order; empty: it failed
  --json                      machine-readable output
  -h, --help                  this text

IDs can be shortened to their last segment if that is unique (`returning`, `list-columns`).
Offsets are UTF-8 byte offsets (start inclusive, end exclusive).
exit codes: 0 ok, 1 bundle not loadable, 2 bad input, 3 no variant for this engine and version.";

/// Why a command failed; decides the exit code.
enum Fail {
    Bundle(String),
    Input(String),
    NoVariant(String),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        match e {
            Error::NoVariant(_) => Fail::NoVariant(e.to_string()),
            _ => Fail::Input(e.to_string()),
        }
    }
}

type Run<T> = std::result::Result<T, Fail>;

#[derive(Default)]
struct Args {
    command: Option<String>,
    id: Option<String>,
    bundle: Option<PathBuf>,
    engine: Option<String>,
    version: Option<String>,
    sql: Option<String>,
    file: Option<PathBuf>,
    settings: Vec<(String, String)>,
    params: Vec<(String, String)>,
    rows: Option<PathBuf>,
    answers: Vec<String>,
    json: bool,
    help: bool,
}

fn name_value(flag: &str, text: String) -> Run<(String, String)> {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), value.to_owned())),
        _ => Err(Fail::Input(format!(
            "{flag} takes NAME=VALUE, got {text:?}"
        ))),
    }
}

fn parse_args(raw: impl IntoIterator<Item = String>) -> Run<Args> {
    let mut args = Args::default();
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        // `--flag=value` and `--flag value`.
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| -> Run<String> {
            inline
                .clone()
                .or_else(|| raw.next())
                .ok_or_else(|| Fail::Input(format!("{name} needs a value")))
        };
        match flag.as_str() {
            "--bundle" => args.bundle = Some(value("--bundle")?.into()),
            "-e" | "--engine" => args.engine = Some(value("--engine")?),
            "-v" | "--version" => args.version = Some(value("--version")?),
            "--sql" => args.sql = Some(value("--sql")?),
            "--file" => args.file = Some(value("--file")?.into()),
            "--setting" => args
                .settings
                .push(name_value("--setting", value("--setting")?)?),
            "--param" => args.params.push(name_value("--param", value("--param")?)?),
            "--rows" => args.rows = Some(value("--rows")?.into()),
            "--answer" => args.answers.push(value("--answer")?),
            "--json" => args.json = true,
            "-h" | "--help" => args.help = true,
            _ if arg.starts_with('-') && arg != "-" => {
                return Err(Fail::Input(format!("unknown option {arg}")));
            }
            _ if args.command.is_none() => args.command = Some(arg),
            _ if args.id.is_none() => args.id = Some(arg),
            _ => return Err(Fail::Input(format!("unexpected argument {arg:?}"))),
        }
    }
    Ok(args)
}

/// `--bundle`, `DBSPEC_BUNDLE`, `db-specs.json` next to the program, the bundle `scripts/build-bundle.sh` builds in
/// this source tree.
fn bundle_path(args: &Args) -> Run<PathBuf> {
    if let Some(path) = &args.bundle {
        return Ok(path.clone());
    }
    if let Some(path) = env::var_os("DBSPEC_BUNDLE") {
        return Ok(path.into());
    }
    let mut candidates = Vec::new();
    if let Some(dir) = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join("db-specs.json"));
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../vendor/database-specs/dist/db-specs.json"),
    );
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| fs::canonicalize(&p).unwrap_or(p))
        .ok_or_else(|| {
            Fail::Bundle("no bundle found: pass --bundle FILE or set DBSPEC_BUNDLE".to_owned())
        })
}

/// An id of `ids`, or the one id whose last `.` segment is `id`.
fn resolve<'a>(ids: &[&'a str], id: &str, kind: &str) -> Run<&'a str> {
    if let Some(exact) = ids.iter().find(|i| **i == id) {
        return Ok(exact);
    }
    let matches: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|i| i.rsplit('.').next() == Some(id))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Fail::Input(format!(
            "unknown {kind} {id:?}; `dbspec-cli list {kind}` lists them"
        ))),
        many => Err(Fail::Input(format!(
            "{kind} {id:?} is ambiguous: {}",
            many.join(", ")
        ))),
    }
}

fn required<'a>(value: &'a Option<String>, what: &str) -> Run<&'a str> {
    value
        .as_deref()
        .ok_or_else(|| Fail::Input(format!("{what} is required")))
}

fn profile<'s>(specs: &'s Specs, args: &Args) -> Run<Profile<'s>> {
    let engine = required(&args.engine, "--engine")?;
    let ids = specs.engine_ids();
    let engine = ids.iter().find(|i| **i == engine).ok_or_else(|| {
        Fail::Input(format!(
            "unknown engine {engine:?}; known: {}",
            ids.join(", ")
        ))
    })?;
    let version: Version = required(&args.version, "--version")?.parse()?;
    let mut profile = specs.profile(engine, version)?;
    for (name, value) in &args.settings {
        profile = profile.with_setting(name, value);
    }
    Ok(profile)
}

fn input(args: &Args) -> Run<String> {
    match (&args.sql, &args.file) {
        (Some(sql), None) => Ok(sql.clone()),
        (None, Some(path)) if path.as_os_str() == "-" => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| Fail::Input(format!("standard input: {e}")))?;
            Ok(text)
        }
        (None, Some(path)) => {
            fs::read_to_string(path).map_err(|e| Fail::Input(format!("{}: {e}", path.display())))
        }
        _ => Err(Fail::Input(
            "give the input with --sql or --file".to_owned(),
        )),
    }
}

fn params(args: &Args) -> Vec<(&str, &str)> {
    args.params
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect()
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).expect("the library writes valid JSON")
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("a JSON value serializes")
    );
}

/// `- text` lines, indented.
fn bullets(indent: &str, items: &[String]) {
    for item in items {
        println!("{indent}- {item}");
    }
}

/// Words separated by spaces, wrapped at 100 columns.
fn wrapped(indent: &str, words: &[String]) {
    let mut line = String::new();
    for word in words {
        if !line.is_empty() && indent.len() + line.len() + 1 + word.len() > 100 {
            println!("{indent}{line}");
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        println!("{indent}{line}");
    }
}

fn server(profile: &Profile) -> String {
    format!("{} {}", profile.engine(), profile.version())
}

// --- commands ---

fn info(specs: &Specs, path: &Path, args: &Args) {
    let counts = json!({
        "engines": specs.engine_ids().len(),
        "protocols": specs.protocol_ids().len(),
        "capabilities": specs.capability_ids().len(),
        "queries": specs.query_ids().len(),
        "operations": specs.operation_ids().len(),
    });
    if args.json {
        print_json(&json!({
            "bundle": path.display().to_string(),
            "format_version": specs.format_version(),
            "supported_format_versions": dbspec::SUPPORTED_FORMAT_VERSIONS,
            "counts": counts,
        }));
        return;
    }
    println!("bundle: {}", path.display());
    println!(
        "format_version: {} (this library reads {:?})",
        specs.format_version(),
        dbspec::SUPPORTED_FORMAT_VERSIONS
    );
    for (kind, n) in counts.as_object().expect("an object") {
        println!("{kind}: {n}");
    }
}

const KINDS: [&str; 5] = ["engine", "protocol", "capability", "query", "operation"];

fn list(specs: &Specs, args: &Args) -> Run<()> {
    let kinds: Vec<&str> = match args.id.as_deref() {
        None => KINDS.to_vec(),
        Some(kind) => vec![KINDS.iter().copied().find(|k| *k == kind).ok_or_else(|| {
            Fail::Input(format!(
                "unknown kind {kind:?}; kinds: {}",
                KINDS.join(", ")
            ))
        })?],
    };
    let mut out = serde_json::Map::new();
    for kind in kinds {
        let ids = match kind {
            "engine" => specs.engine_ids(),
            "protocol" => specs.protocol_ids(),
            "capability" => specs.capability_ids(),
            "query" => specs.query_ids(),
            _ => specs.operation_ids(),
        };
        let title = |id: &str| match kind {
            "engine" => specs.engine_name(id),
            "capability" => specs.capability_title(id),
            "query" => specs.query_title(id),
            "operation" => specs.operation_title(id),
            _ => None,
        };
        if args.json {
            let items: Vec<Value> = ids
                .iter()
                .map(|id| json!({"id": id, "title": title(id)}))
                .collect();
            out.insert(kind.to_owned(), Value::Array(items));
            continue;
        }
        println!("{kind}:");
        let width = ids.iter().map(|id| id.len()).max().unwrap_or(0);
        for id in ids {
            println!("  {id:<width$}  {}", title(id).unwrap_or(""));
        }
    }
    if args.json {
        print_json(&Value::Object(out));
    }
    Ok(())
}

fn keywords_line(profile: &Profile) -> String {
    match profile.keywords() {
        None => "no keyword list applies".to_owned(),
        Some(k) => format!(
            "list of {} ({}, {}){}",
            k.version(),
            k.method(),
            if k.complete() {
                "complete"
            } else {
                "reserved words only"
            },
            if k.exact() {
                ""
            } else {
                "; approximate: another version's list"
            }
        ),
    }
}

fn profile_cmd(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    if args.json {
        print_json(&parse_json(&profile.to_json()));
        return Ok(());
    }
    println!(
        "{} {}  (engine: {})",
        profile.name(),
        profile.version(),
        profile.engine()
    );
    for (name, value) in profile.settings() {
        println!("setting {name} = {value}");
    }
    println!("keywords: {}", keywords_line(&profile));
    println!("capabilities:");
    let ids = specs.capability_ids();
    let width = ids.iter().map(|id| id.len()).max().unwrap_or(0);
    for id in ids {
        let c = profile.capability(id)?;
        println!(
            "  {id:<width$}  {:<11}  {}",
            c.status.as_str(),
            specs.capability_title(id).unwrap_or("")
        );
        bullets(&" ".repeat(width + 4), c.notes);
    }
    Ok(())
}

fn capability(specs: &Specs, args: &Args) -> Run<()> {
    let id = resolve(
        &specs.capability_ids(),
        required(&args.id, "a capability id")?,
        "capability",
    )?;
    let profile = profile(specs, args)?;
    let c = profile.capability(id)?;
    let title = specs.capability_title(id).unwrap_or("");
    if args.json {
        print_json(&json!({
            "id": id, "title": title, "engine": profile.engine(),
            "version": profile.version().to_string(), "status": c.status.as_str(), "notes": c.notes,
        }));
        return Ok(());
    }
    println!("{id} - {title}");
    println!("{}: {}", server(&profile), c.status.as_str());
    bullets("  ", c.notes);
    Ok(())
}

fn keyword_status(status: KeywordStatus) -> &'static str {
    match status {
        KeywordStatus::Reserved => "reserved",
        KeywordStatus::Nonreserved => "nonreserved",
        KeywordStatus::NotKeyword => "not a keyword",
        KeywordStatus::NotReserved => "not reserved (whether it is a keyword is unknown)",
        KeywordStatus::Unknown => "unknown (no keyword list)",
    }
}

fn keywords(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let list = profile.keywords();
    if args.json {
        let list = list.map_or(Value::Null, |k| {
            json!({
                "version": k.version(), "exact": k.exact(), "method": k.method(), "complete": k.complete(),
                "notes": k.notes(), "reserved": k.reserved(), "nonreserved": k.nonreserved(),
            })
        });
        let out = match &args.id {
            Some(word) => {
                json!({"word": word, "status": keyword_status(profile.keyword(word)), "list": list})
            }
            None => list,
        };
        print_json(&out);
        return Ok(());
    }
    println!("{}: {}", server(&profile), keywords_line(&profile));
    if let Some(word) = &args.id {
        println!("{word}: {}", keyword_status(profile.keyword(word)));
        return Ok(());
    }
    if let Some(k) = list {
        bullets("  ", k.notes());
        println!("reserved ({}):", k.reserved().len());
        wrapped("  ", k.reserved());
        println!("nonreserved ({}):", k.nonreserved().len());
        wrapped("  ", k.nonreserved());
    }
    Ok(())
}

fn tokens(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let sql = input(args)?;
    if args.json {
        print_json(&parse_json(&profile.tokens_json(&sql)?));
        return Ok(());
    }
    for t in profile.tokens(&sql)? {
        let mut line = format!(
            "{:>6}-{:<6} {:<17} {:?}",
            t.start,
            t.end,
            t.kind.as_str(),
            &sql[t.start..t.end]
        );
        if let Some(sub) = t.sub {
            line.push_str(&format!("  sub={sub}"));
        }
        if let Some(v) = t.version {
            line.push_str(&format!("  version={v}"));
        }
        if let Some(term) = &t.terminator {
            line.push_str(&format!("  terminator={term:?}"));
        }
        if let Some(n) = t.count {
            line.push_str(&format!("  count={n}"));
        }
        if t.unterminated {
            line.push_str("  unterminated");
        }
        println!("{line}");
    }
    Ok(())
}

fn statement(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let sql = input(args)?;
    let mut out = Vec::new();
    for unit in profile.split(&sql)? {
        let text = &sql[unit.start..unit.end];
        // A command of the client program is no statement.
        let statements = if unit.kind == UnitKind::ClientCommand {
            Vec::new()
        } else {
            profile.classify(text)?
        };
        if args.json {
            out.push(
                json!({"kind": unit.kind.as_str(), "start": unit.start, "sql": text,
                "statements": if unit.kind == UnitKind::ClientCommand { json!([]) }
                              else { parse_json(&profile.classify_json(text)?) }}),
            );
            continue;
        }
        println!("-- {} {}-{}", unit.kind.as_str(), unit.start, unit.end);
        for s in statements {
            println!("{}", &text[s.start..s.end]);
            match s.info {
                None => println!("  unknown statement"),
                Some(i) => {
                    let changes = i.changes.names();
                    println!(
                        "  {} (rule {}): rows {}, writes {}, transaction {}{}",
                        i.class,
                        i.rule,
                        i.rows.as_str(),
                        i.writes.as_str(),
                        i.transaction.as_str(),
                        if changes.is_empty() {
                            String::new()
                        } else {
                            format!(", changes {}", changes.join(", "))
                        }
                    );
                }
            }
        }
    }
    if args.json {
        print_json(&Value::Array(out));
    }
    Ok(())
}

fn errors(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let mut error = ServerError::default();
    for (name, value) in &args.params {
        let number = || {
            value
                .parse::<u32>()
                .map(Some)
                .map_err(|_| Fail::Input(format!("--param {name}: not a number: {value:?}")))
        };
        match name.as_str() {
            "code" => error.code = Some(value),
            "message" => error.message = Some(value),
            "position" => error.position = number()?,
            "line" => error.line = number()?,
            "severity" => error.severity = number()?,
            _ => {
                return Err(Fail::Input(format!(
                    "unknown parameter {name:?}; an error has code, message, position, line, severity"
                )));
            }
        }
    }
    let sql = if args.sql.is_some() || args.file.is_some() {
        Some(input(args)?)
    } else {
        None
    };
    if args.json {
        let mut out = json!({"error": parse_json(&profile.error_info_json(&error))});
        if let Some(sql) = &sql {
            out["location"] = parse_json(&profile.locate_error_json(sql, &error)?);
        }
        print_json(&out);
        return Ok(());
    }
    let info = profile.error_info(&error);
    println!("class: {}", info.class);
    let retry = info.retry.map(|r| r.as_str());
    for (label, value) in [
        ("name", info.name),
        ("sqlstate", info.sqlstate),
        ("kind", info.kind),
        ("retry the", retry),
        ("rule", info.rule),
    ] {
        if let Some(value) = value {
            println!("{label}: {value}");
        }
    }
    let Some(sql) = sql else { return Ok(()) };
    match profile.locate_error(&sql, &error)? {
        None => println!("location: unknown"),
        Some(l) => match l.range {
            None => println!("location: none (rule {})", l.rule),
            Some((start, end)) => println!(
                "location: {start}-{end} {:?} (rule {}{})",
                &sql[start..end],
                l.rule,
                if l.hint { ", a hint only" } else { "" }
            ),
        },
    }
    Ok(())
}

fn complete(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let marked = input(args)?;
    let mut marker = "|";
    for (name, value) in &args.params {
        match name.as_str() {
            "cursor" if !value.is_empty() => marker = value,
            _ => {
                return Err(Fail::Input(format!(
                    "unknown parameter {name:?}; complete has cursor"
                )));
            }
        }
    }
    let Some(offset) = marked.find(marker) else {
        return Err(Fail::Input(format!(
            "write the cursor as {marker} in the input"
        )));
    };
    let sql = marked.replacen(marker, "", 1);
    if args.json {
        print_json(&parse_json(&profile.complete_json(&sql, offset)?));
        return Ok(());
    }
    let c = profile.complete(&sql, offset)?;
    let slots: Vec<&str> = c.slots.iter().map(|s| s.as_str()).collect();
    println!(
        "fits: {}",
        if slots.is_empty() {
            "nothing to complete".to_owned()
        } else {
            slots.join(", ")
        }
    );
    let columns = |columns: &Option<Vec<String>>| {
        columns
            .as_ref()
            .map_or(String::new(), |c| format!(" ({})", c.join(", ")))
    };
    let relation = |r: &dbspec::Relation| {
        let alias = r
            .alias
            .as_ref()
            .map_or(String::new(), |a| format!(" AS {a}"));
        let name = r.name.as_deref().unwrap_or("(subquery)");
        format!("{name}{alias} [{}]{}", r.kind.as_str(), columns(&r.columns))
    };
    if let Some(q) = &c.qualifier {
        let named = q.relation.map(|k| relation(&c.relations[k]));
        println!(
            "after: {}. = {}",
            q.text,
            named.as_deref().unwrap_or("a schema or unknown")
        );
    }
    for r in &c.relations {
        println!("in scope: {}", relation(r));
    }
    for cte in &c.ctes {
        println!("CTE: {}{}", cte.name, columns(&cte.columns));
    }
    let (start, end) = c.replace;
    println!("replaces: {start}-{end} {:?}", &sql[start..end]);
    if let Some(s) = &c.signature {
        let argument = s
            .call
            .argument
            .map_or("?".to_owned(), |a| (a + 1).to_string());
        println!("in call: {}, argument {argument}", s.call.function);
        for p in &s.params {
            let values = if p.values.is_empty() {
                String::new()
            } else {
                format!(": {}", p.values.join(", "))
            };
            println!("  parameter {} ({}){values}", p.name, p.slot.as_str());
        }
    }
    Ok(())
}

fn functions(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    if args.json {
        print_json(&parse_json(&profile.functions_json(args.id.as_deref())));
        return Ok(());
    }
    let functions = args
        .id
        .as_deref()
        .map_or_else(|| profile.functions(), |n| profile.functions_named(n));
    if functions.is_empty() {
        println!("none known");
    }
    for f in functions
        .iter()
        .filter(|f| args.id.is_some() || !f.internal)
    {
        println!(
            "{} [{}]  {}",
            f.name,
            f.kinds.join(", "),
            f.description.unwrap_or("")
        );
        if args.id.is_none() {
            continue;
        }
        for form in f.form_texts() {
            println!("  {form}");
        }
        for s in &f.signatures {
            let arguments = match (&s.params, s.arity, s.min_arity) {
                (Some(params), _, _) => params
                    .iter()
                    .map(|p| {
                        let name = p.name.as_ref().map_or(String::new(), |n| format!("{n} "));
                        let optional = if p.optional { " (optional)" } else { "" };
                        let variadic = if p.variadic { "..." } else { "" };
                        format!("{name}{}{variadic}{optional}", p.ty)
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                (None, Some(n), _) => format!("{n} arguments"),
                (None, None, Some(n)) => format!("{n} or more arguments"),
                _ => "?".to_owned(),
            };
            let returns = s
                .returns
                .as_ref()
                .map_or(String::new(), |r| format!(" -> {r}"));
            println!("  ({arguments}){returns}");
        }
        if let Some(docs) = f.docs {
            println!("  {docs}");
        }
    }
    Ok(())
}

fn types(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    if args.json {
        print_json(&parse_json(&profile.types_json()));
        return Ok(());
    }
    for t in profile.types() {
        println!(
            "{} [{}]  {}",
            t.name,
            t.category,
            t.description.unwrap_or("")
        );
        for s in &t.spellings {
            let mut uses = Vec::new();
            if s.column {
                uses.push("column");
            }
            if s.cast == Some(true) {
                uses.push("CAST");
            }
            println!("  {}  ({})", s.name, uses.join(", "));
        }
    }
    Ok(())
}

fn highlight(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let sql = input(args)?;
    if args.json {
        print_json(&parse_json(&profile.highlight_json(&sql)?));
        return Ok(());
    }
    for c in profile.highlight(&sql)? {
        println!(
            "{:>6}-{:<6} {:<19} {:?}",
            c.start,
            c.end,
            c.class.as_str(),
            &sql[c.start..c.end]
        );
    }
    Ok(())
}

fn split(specs: &Specs, args: &Args) -> Run<()> {
    let profile = profile(specs, args)?;
    let sql = input(args)?;
    let mut options = SplitOptions::default();
    for (name, value) in params(args) {
        match (name, value) {
            ("whole_executable_comments", "true") => options.whole_executable_comments = true,
            ("whole_executable_comments", "false") => options.whole_executable_comments = false,
            _ => {
                return Err(Fail::Input(format!(
                    "split takes --param whole_executable_comments=true or false, got {name}={value}"
                )));
            }
        }
    }
    if args.json {
        print_json(&parse_json(&profile.split_json_with(&sql, options)?));
        return Ok(());
    }
    for u in profile.split_with(&sql, options)? {
        let repeat = u.repeat.map(|n| format!(" (x{n})")).unwrap_or_default();
        println!("-- {} {}-{}{repeat}", u.kind.as_str(), u.start, u.end);
        println!("{}", &sql[u.start..u.end]);
    }
    Ok(())
}

fn query(specs: &Specs, args: &Args) -> Run<()> {
    let id = resolve(
        &specs.query_ids(),
        required(&args.id, "a query id")?,
        "query",
    )?;
    let profile = profile(specs, args)?;
    let q = profile.query(id)?;
    let params = params(args);
    let rendered = (!params.is_empty())
        .then(|| q.render(&params))
        .transpose()?;
    let rows = match &args.rows {
        Some(path) => {
            let raw = fs::read_to_string(path)
                .map_err(|e| Fail::Input(format!("{}: {e}", path.display())))?;
            Some(parse_json(&q.transform_json(&params, &raw)?))
        }
        None => None,
    };
    if args.json {
        let mut out = json!({"query": parse_json(&q.info_json())});
        if let Some(r) = &rendered {
            out["rendered"] = parse_json(&r.to_json());
        }
        if let Some(rows) = rows {
            out["rows"] = rows;
        }
        print_json(&out);
        return Ok(());
    }
    println!("{id} - {}", q.title());
    println!("variant for {}", server(&profile));
    let list: Vec<String> = q
        .parameters()
        .iter()
        .map(|p| format!(":{} ({})", p.name, p.ty.as_str()))
        .collect();
    println!(
        "parameters: {}",
        if list.is_empty() {
            "none".to_owned()
        } else {
            list.join(", ")
        }
    );
    println!("result columns:");
    for c in q.columns() {
        let values = if c.values.is_empty() {
            String::new()
        } else {
            format!(" one of {}", c.values.join(", "))
        };
        let null = if c.nullable { "" } else { " NOT NULL" };
        println!("  {}: {}{null}{values}", c.name, c.ty.as_str());
    }
    let extra = q.extra_columns();
    if !extra.is_empty() {
        println!("extra columns: {}", extra.join(", "));
    }
    println!(
        "transform: {}",
        if q.has_transform() {
            "yes (raw rows need --rows to become contract rows)"
        } else {
            "no (the SQL returns the contract's columns)"
        }
    );
    println!("sql:\n{}", q.sql().trim_end());
    if let Some(r) = rendered {
        println!("rendered:\n{}", r.sql.trim_end());
        let places: Vec<String> = r
            .placeholders
            .iter()
            .map(|p| format!(":{} {}-{}", p.name, p.start, p.end))
            .collect();
        println!("placeholders: {}", places.join(", "));
    }
    if let Some(rows) = rows {
        println!("rows:");
        print_json(&rows);
    }
    Ok(())
}

fn operation(specs: &Specs, args: &Args) -> Run<()> {
    let id = resolve(
        &specs.operation_ids(),
        required(&args.id, "an operation id")?,
        "operation",
    )?;
    let profile = profile(specs, args)?;
    let op = profile.operation(id)?;
    let params = params(args);
    let statements = (!params.is_empty())
        .then(|| op.render(&params))
        .transpose()?;
    if args.json {
        let mut out = json!({"operation": parse_json(&op.info_json())});
        if let Some(s) = &statements {
            out["rendered"] = json!({"statements": s});
        }
        print_json(&out);
        return Ok(());
    }
    println!("{id} - {}", op.title());
    if let Some(d) = op.description() {
        println!("{d}");
    }
    let list: Vec<String> = op
        .parameters()
        .iter()
        .map(|p| format!("{} ({})", p.name, p.kind.as_str()))
        .collect();
    println!("parameters: {}", list.join(", "));
    println!(
        "{}: {}, method: {}",
        server(&profile),
        op.status().as_str(),
        op.method().as_str()
    );
    for (i, t) in op.templates().iter().enumerate() {
        if op.templates().len() == 1 {
            println!("template: {}", t.trim_end());
        } else {
            println!("step {}: {}", i + 1, t.trim_end());
        }
    }
    if let Some(call) = op.protocol_call() {
        println!("protocol call: {call}");
    }
    match op.result_column() {
        Some(dbspec::ResultColumnRef::Position(n)) => println!("result column: {n}"),
        Some(dbspec::ResultColumnRef::Name(n)) => println!("result column: {n}"),
        None => {}
    }
    if !op.requires().is_empty() {
        println!("requires: {}", op.requires().join(", "));
    }
    if let Some(t) = op.transactional() {
        println!(
            "transactional: {}",
            if t { "yes (can be rolled back)" } else { "no" }
        );
    }
    if !op.caveats().is_empty() {
        println!("caveats:");
        bullets("  ", op.caveats());
    }
    if !op.notes().is_empty() {
        println!("notes:");
        bullets("  ", op.notes());
    }
    if let Some(statements) = statements {
        println!("rendered:");
        for s in statements {
            println!("{}", s.trim_end());
        }
    }
    Ok(())
}

fn query_text(q: DetectionQuery) -> String {
    match q.sql() {
        Some(sql) => sql.to_owned(),
        None => "handshake (the version text the server sent on connect)".to_owned(),
    }
}

fn detect(specs: &Specs, args: &Args) -> Run<()> {
    let protocol = resolve(
        &specs.protocol_ids(),
        required(&args.id, "a protocol id")?,
        "protocol",
    )?;
    let queries = specs.detection_queries(protocol)?;
    let detected = if args.answers.is_empty() {
        None
    } else {
        let answer = |q: DetectionQuery| {
            let i = queries.iter().position(|x| *x == q)?;
            args.answers.get(i).filter(|a| !a.is_empty()).cloned()
        };
        Some(specs.detect(protocol, answer)?)
    };
    if args.json {
        let list: Vec<Value> = queries
            .iter()
            .map(|q| json!({"sql": q.sql(), "handshake": q.sql().is_none()}))
            .collect();
        let mut out = json!({"protocol": protocol, "queries": list});
        if let Some(d) = detected {
            out["detected"] = d.map_or(
                Value::Null,
                |d| json!({"engine": d.engine, "version": d.version.to_string()}),
            );
        }
        print_json(&out);
        return Ok(());
    }
    println!("detection on {protocol} asks, in this order:");
    for (i, q) in queries.iter().enumerate() {
        let answer = args
            .answers
            .get(i)
            .map(|a| {
                if a.is_empty() {
                    "  <- failed".to_owned()
                } else {
                    format!("  <- {a:?}")
                }
            })
            .unwrap_or_default();
        println!("  {}. {}{answer}", i + 1, query_text(*q));
    }
    match detected {
        None => println!("answer them with --answer TEXT, in this order (empty: the query failed)"),
        Some(None) => println!("no engine of {protocol} matched"),
        Some(Some(d)) => println!(
            "detected: {} {} (engine: {})",
            specs.engine_name(d.engine).unwrap_or(d.engine),
            d.version,
            d.engine
        ),
    }
    Ok(())
}

fn run(args: &Args) -> Run<()> {
    let Some(command) = args.command.as_deref() else {
        return Err(Fail::Input("no command; --help lists them".to_owned()));
    };
    let path = bundle_path(args)?;
    let specs =
        Specs::from_path(&path).map_err(|e| Fail::Bundle(format!("{}: {e}", path.display())))?;
    match command {
        "info" => {
            info(&specs, &path, args);
            Ok(())
        }
        "list" => list(&specs, args),
        "profile" => profile_cmd(&specs, args),
        "capability" => capability(&specs, args),
        "keywords" => keywords(&specs, args),
        "tokens" => tokens(&specs, args),
        "split" => split(&specs, args),
        "highlight" => highlight(&specs, args),
        "statement" => statement(&specs, args),
        "complete" => complete(&specs, args),
        "functions" => functions(&specs, args),
        "types" => types(&specs, args),
        "errors" => errors(&specs, args),
        "query" => query(&specs, args),
        "operation" => operation(&specs, args),
        "detect" => detect(&specs, args),
        _ => Err(Fail::Input(format!(
            "unknown command {command:?}; --help lists them"
        ))),
    }
}

fn main() -> ExitCode {
    let result = parse_args(env::args().skip(1)).and_then(|args| {
        if args.help {
            println!("{USAGE}");
            Ok(())
        } else {
            run(&args)
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(fail) => {
            let (code, message) = match fail {
                Fail::Bundle(m) => (1, m),
                Fail::Input(m) => (2, m),
                Fail::NoVariant(m) => (3, m),
            };
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}
