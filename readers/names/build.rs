//! Compiles Postgres' parser from the sources of the pinned crate `pg_query`, which cargo fetches and checks against Cargo.lock.
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let c = sources().join("libpg_query");
    let list = |d: &str| -> Vec<PathBuf> {
        let mut l: Vec<PathBuf> = std::fs::read_dir(c.join(d))
            .unwrap_or_else(|e| panic!("{}: {e}", c.join(d).display()))
            .map(|f| f.expect("a folder can be read").path())
            .collect();
        l.retain(|p| p.extension().is_some_and(|e| e == "c"));
        l.sort();
        l
    };
    let target = std::env::var("TARGET").expect("cargo names the target");
    let mut b = cc::Build::new();
    b.files(list("src")).files(list("src/postgres"));
    for f in [
        "vendor/xxhash/xxhash.c",
        "vendor/upb/upb.c",
        "vendor/upb/third_party/utf8_range/utf8_range.c",
        "protobuf/pg_query.upb_minitable.c",
    ] {
        b.file(c.join(f));
    }
    for i in [
        "",
        "vendor",
        "vendor/upb",
        "vendor/upb/third_party/utf8_range",
        "src/postgres/include",
        "src/include",
    ] {
        b.include(c.join(i));
    }
    if target.contains("windows") {
        b.include(c.join("src/postgres/include/port/win32"));
        if target.contains("msvc") {
            b.include(c.join("src/postgres/include/port/win32_msvc"));
        }
    }
    if !target.contains("msvc") {
        b.flag("-fno-strict-aliasing").flag("-fwrapv");
    }
    b.warnings(false).compile("pg_query");
}

/// Where cargo keeps the crate's sources.
fn sources() -> PathBuf {
    let cargo = std::env::var("CARGO").expect("cargo names itself");
    let here = std::env::var("CARGO_MANIFEST_DIR").expect("cargo names the folder");
    let ask = |more: &[&str]| {
        Command::new(&cargo)
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(more)
            .current_dir(&here)
            .output()
            .expect("cargo can be started")
    };
    // Without the net first; it is asked only when the crate isn't here yet.
    let mut out = ask(&["--offline"]);
    if !out.status.success() {
        out = ask(&[]);
    }
    assert!(out.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cargo writes JSON");
    let p = j["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == "pg_query")
        .and_then(|p| p["manifest_path"].as_str())
        .expect("Cargo.toml names pg_query");
    Path::new(p).parent().expect("a file has a folder").to_path_buf()
}
