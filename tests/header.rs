//! `include/dbspec.h` is checked in and must match what cbindgen generates from `src/ffi.rs`.
//! Regenerate it with `DBSPEC_UPDATE_HEADER=1 cargo test --test header`.

use std::path::Path;

#[test]
fn header_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = cbindgen::Config::from_file(root.join("cbindgen.toml")).expect("cbindgen.toml");
    let mut generated = Vec::new();
    cbindgen::Builder::new()
        .with_crate(root)
        .with_config(config)
        .generate()
        .expect("cbindgen")
        .write(&mut generated);
    let generated = String::from_utf8(generated).expect("UTF-8 header");

    let path = root.join("include/dbspec.h");
    if std::env::var_os("DBSPEC_UPDATE_HEADER").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &generated).unwrap();
        return;
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        stored == generated,
        "include/dbspec.h is out of date; run: DBSPEC_UPDATE_HEADER=1 cargo test --test header"
    );
}
