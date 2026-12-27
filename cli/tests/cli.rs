//! The program against the bundle built from the submodule (`scripts/build-bundle.sh`) or `DBSPEC_BUNDLE`: every
//! command once in text and JSON, and the exit codes. The answers themselves are the library's, tested with the
//! conformance fixtures in the library's tests.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn bundle() -> PathBuf {
    let path = std::env::var_os("DBSPEC_BUNDLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../vendor/database-specs/dist/db-specs.json")
        });
    assert!(
        path.is_file(),
        "bundle {} not found: run scripts/build-bundle.sh or set DBSPEC_BUNDLE",
        path.display()
    );
    path
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dbspec-cli"))
        .arg("--bundle")
        .arg(bundle())
        .args(args)
        .output()
        .expect("dbspec-cli runs")
}

fn ok(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8 output")
}

fn json(args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    serde_json::from_str(&ok(&args)).expect("JSON output")
}

fn code(args: &[&str]) -> i32 {
    run(args).status.code().expect("an exit code")
}

#[test]
fn info_and_list() {
    assert!(ok(&["info"]).contains("format_version"));
    let v = json(&["list"]);
    for kind in ["engine", "protocol", "capability", "query", "operation"] {
        assert!(!v[kind].as_array().unwrap().is_empty(), "{kind}");
    }
    let engines = json(&["list", "engine"]);
    assert!(
        engines["engine"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["title"].is_string())
    );
}

#[test]
fn profile_matches_the_library() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    for engine in specs.engine_ids() {
        let profile = specs.profile(engine, "8.0".parse().unwrap()).unwrap();
        let expected: Value = serde_json::from_str(&profile.to_json()).unwrap();
        assert_eq!(
            json(&["profile", "-e", engine, "-v", "8.0"]),
            expected,
            "{engine}"
        );
        assert!(ok(&["profile", "-e", engine, "-v", "8.0"]).contains("capabilities:"));
    }
}

#[test]
fn tokens_and_split_match_the_library() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    let sql = "SELECT 'a'; -- x\nSELECT 2";
    for engine in specs.engine_ids() {
        let profile = specs.profile(engine, "8.0".parse().unwrap()).unwrap();
        let (Ok(tokens), Ok(units)) = (profile.tokens_json(sql), profile.split_json(sql)) else {
            continue; // no lexical spec
        };
        let args = ["-e", engine, "-v", "8.0", "--sql", sql];
        let tokens: Value = serde_json::from_str(&tokens).unwrap();
        let units: Value = serde_json::from_str(&units).unwrap();
        assert_eq!(json(&[&["tokens"], &args[..]].concat()), tokens, "{engine}");
        assert_eq!(json(&[&["split"], &args[..]].concat()), units, "{engine}");
        assert!(ok(&[&["split"], &args[..]].concat()).starts_with("-- "));
        let classes: Value = serde_json::from_str(&profile.highlight_json(sql).unwrap()).unwrap();
        assert_eq!(
            json(&[&["highlight"], &args[..]].concat()),
            classes,
            "{engine}"
        );
    }
}

#[test]
fn split_keeps_executable_comments_whole_on_request() {
    let sql = "/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END */; SELECT 3;";
    let args = ["split", "-e", "mysql", "-v", "8.4", "--sql", sql];
    let units = |extra: &[&str]| json(&[&args[..], extra].concat()).as_array().unwrap().len();
    assert_eq!(units(&[]), 4);
    assert_eq!(units(&["--param", "whole_executable_comments=true"]), 2);
}

#[test]
fn capability_keywords_query_operation() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    let engine = specs.engine_ids()[0];
    let capability = specs.capability_ids()[0];
    let v = json(&["capability", capability, "-e", engine, "-v", "8"]);
    assert_eq!(v["id"], capability);
    assert!(
        ["supported", "partial", "unsupported", "unknown"].contains(&v["status"].as_str().unwrap())
    );
    // Short ids: the last segment.
    let short = capability.rsplit('.').next().unwrap();
    if specs
        .capability_ids()
        .iter()
        .filter(|i| i.ends_with(&format!(".{short}")))
        .count()
        == 1
    {
        assert_eq!(
            json(&["capability", short, "-e", engine, "-v", "8"])["id"],
            capability
        );
    }
    let k = json(&["keywords", "SELECT", "-e", engine, "-v", "8"]);
    assert_eq!(k["word"], "SELECT");

    // Every query and operation for one engine, and the first of each for every engine: an answer, or exit 3
    // (no variant, not implemented).
    let first = specs.engine_ids()[0];
    let mut cases: Vec<(&str, &str, &str)> = Vec::new();
    for id in specs.query_ids() {
        cases.push(("query", id, first));
    }
    for id in specs.operation_ids() {
        cases.push(("operation", id, first));
    }
    for engine in specs.engine_ids() {
        cases.push(("query", specs.query_ids()[0], engine));
        cases.push(("operation", specs.operation_ids()[0], engine));
    }
    for (command, id, engine) in cases {
        let out = run(&[command, id, "-e", engine, "-v", "8", "--json"]);
        match out.status.code() {
            Some(0) => {
                let v: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(v[command]["id"], id);
            }
            c => assert_eq!(c, Some(3), "{command} {id} {engine}"),
        }
    }
}

#[test]
fn errors_and_statements() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    for engine in specs.engine_ids() {
        let server = ["-e", engine, "-v", "8.0"];
        let error = json(
            &[
                &[
                    "errors",
                    "--param",
                    "code=no-such-code",
                    "--sql",
                    "SELECT 1",
                ],
                &server[..],
            ]
            .concat(),
        );
        assert_eq!(error["error"]["class"], "other", "{engine}");
        assert!(error["location"].is_null(), "{engine}");
        let units = json(&[&["statement", "--sql", "SELECT 1"], &server[..]].concat());
        assert_eq!(
            units[0]["statements"][0]["statement"]["class"], "dml.select",
            "{engine}"
        );
        assert!(
            ok(&[&["statement", "--sql", "SELECT 1"], &server[..]].concat()).contains("rows yes")
        );
    }
    assert_eq!(
        code(&[
            "errors",
            "-e",
            specs.engine_ids()[0],
            "-v",
            "8",
            "--param",
            "line=x"
        ]),
        2
    );
}

#[test]
fn completion_and_catalogues() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    for engine in specs.engine_ids() {
        let server = ["-e", engine, "-v", "8.0"];
        let answer = json(&[&["complete", "--sql", "SELECT * FROM |"], &server[..]].concat());
        assert_eq!(answer["slots"][0], "relation", "{engine}");
        assert!(
            ok(&[&["complete", "--sql", "SELECT x.| FROM t x"], &server[..]].concat())
                .contains("fits: column")
        );
        for list in ["functions", "types"] {
            assert!(
                json(&[&[list], &server[..]].concat()).is_array(),
                "{engine}"
            );
            ok(&[&[list], &server[..]].concat());
        }
    }
    let engine = specs.engine_ids()[0];
    assert_eq!(
        code(&["complete", "-e", engine, "-v", "8", "--sql", "SELECT 1"]),
        2
    );
}

#[test]
fn detect() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    for protocol in specs.protocol_ids() {
        let v = json(&["detect", protocol]);
        assert!(!v["queries"].as_array().unwrap().is_empty(), "{protocol}");
        assert!(v.get("detected").is_none());
        // Garbage answers: nothing matches, still exit 0.
        let v = json(&[
            "detect", protocol, "--answer", "?", "--answer", "?", "--answer", "?",
        ]);
        assert!(v["detected"].is_null(), "{protocol}");
    }
}

#[test]
fn exit_codes() {
    let specs = dbspec::Specs::from_path(bundle()).unwrap();
    let engine = specs.engine_ids()[0];
    assert_eq!(code(&[]), 2);
    assert_eq!(code(&["nonsense"]), 2);
    assert_eq!(code(&["profile", "-e", "no-such-engine", "-v", "1"]), 2);
    assert_eq!(code(&["profile", "-e", engine, "-v", "x.y"]), 2);
    assert_eq!(
        code(&["query", "no-such-query", "-e", engine, "-v", "8"]),
        2
    );
    assert_eq!(code(&["tokens", "-e", engine, "-v", "8"]), 2);
    let out = Command::new(env!("CARGO_BIN_EXE_dbspec-cli"))
        .args(["--bundle", "/no/such/bundle.json", "info"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(ok(&["--help"]).contains("usage:"));
}
