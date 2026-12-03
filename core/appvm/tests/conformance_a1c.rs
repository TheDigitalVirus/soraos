//! Conformance A1c (subconjunto WASI 0.2) no runtime do Core (headless),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_a1c.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a1c").join(name)).unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(repo_root().join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a1c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn run(file: &str, caps: &str) -> sora_appvm::Report {
    run_with(
        &manifest(caps),
        &component(file),
        1_000_000,
        Headless::default(),
    )
    .0
    .unwrap()
}

fn logs(r: &sora_appvm::Report) -> Vec<&str> {
    r.logs.iter().map(|(_, m)| m.as_str()).collect()
}

#[test]
fn wasi_basics() {
    let r = run("wasi.wat", "\"log\"");
    assert_eq!(r.status, Status::Ok);
    assert_eq!(logs(&r), ["conf-a1c", "SORA_EDITION", "wasi ok"]);
}

#[test]
fn exit_ok_stops_the_app_successfully() {
    let r = run("exit.wat", "\"log\"");
    assert_eq!(r.status, Status::Ok);
    assert_eq!(logs(&r), ["antes"]);
}

#[test]
fn exit_with_code_is_an_error() {
    let r = run("exitcode.wat", "");
    assert_eq!(r.status, Status::AppError("o app saiu com código 3".into()));
}

#[test]
fn pollables_are_refused() {
    let r = run("pollable.wat", "");
    assert!(
        matches!(&r.status, Status::Trap(m) if m.contains("pollables")),
        "{:?}",
        r.status
    );
}

#[test]
fn extra_arguments_follow_the_app_name() {
    let mut p = Headless::default();
    p.args = vec!["--verbose".into()];
    let r = run_with(&manifest("\"log\""), &component("wasi.wat"), 1_000_000, p)
        .0
        .unwrap();
    assert_eq!(logs(&r)[0], "conf-a1c");
}
