//! The Pascal binding's native unit (`bindings/pascal/src/DbSpec.Native.pas`) must declare every function and
//! constant of `include/dbspec.h` and the same ABI version. Its behaviour is tested by `scripts/pascal-test.sh`
//! (needs Free Pascal); this check runs with `cargo test`, so an ABI change cannot forget the binding.

use std::path::Path;

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect(path)
}

/// Function names declared in the header (`... dbspec_name(`).
fn header_functions(header: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in header.lines() {
        if line.starts_with(' ') || line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        if let Some(open) = line.find('(') {
            let head = &line[..open];
            if let Some(start) = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                let name = &head[start + 1..];
                if name.starts_with("dbspec_") {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

/// `DBSPEC_NAME = value` from `#define` and enum lines.
fn header_constants(header: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for line in header.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#define DBSPEC_") {
            let mut parts = rest.split_whitespace();
            if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                found.push((format!("DBSPEC_{name}"), value.to_string()));
            }
        } else if line.starts_with("DBSPEC_") && line.ends_with(',') {
            if let Some((name, value)) = line.trim_end_matches(',').split_once(" = ") {
                found.push((name.to_string(), value.to_string()));
            }
        }
    }
    found
}

#[test]
fn native_unit_declares_the_whole_header() {
    let header = read("include/dbspec.h");
    let unit = read("bindings/pascal/src/DbSpec.Native.pas");
    let functions = header_functions(&header);
    assert!(
        functions.len() > 50,
        "header parsing found only {functions:?}"
    );
    for name in &functions {
        let declared = unit.contains(&format!("  {name}: function"))
            || unit.contains(&format!("  {name}: procedure"));
        assert!(declared, "{name} is not declared in DbSpec.Native.pas");
        assert!(
            unit.contains(&format!("Add('{name}', @@{name});")),
            "{name} is not in the export table of DbSpec.Native.pas"
        );
    }
    let exports = unit.matches("Add('dbspec_").count();
    assert_eq!(
        exports,
        functions.len(),
        "DbSpec.Native.pas resolves functions the header lacks"
    );

    let constants = header_constants(&header);
    assert!(
        constants
            .iter()
            .any(|(n, _)| n == "DBSPEC_ABI_VERSION_MINOR")
    );
    for (name, value) in &constants {
        assert!(
            unit.contains(&format!("  {name} = {value};")),
            "{name} = {value} is not in DbSpec.Native.pas"
        );
    }
}
