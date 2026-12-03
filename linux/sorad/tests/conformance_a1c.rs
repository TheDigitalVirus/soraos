//! Conformance A1c (subconjunto WASI 0.2, ADR-010) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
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
        .expect("componente inválido (assinatura não bate com o WIT?)")
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a1c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt
}

fn logs(out: &sorad::RunOutcome) -> Vec<&str> {
    out.logs.iter().map(|(_, m)| m.as_str()).collect()
}

#[test]
fn wasi_basics() {
    let out = runtime()
        .run_bytes(manifest("\"log\""), &component("wasi.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(logs(&out), ["conf-a1c", "SORA_EDITION", "wasi ok"]);
}

#[test]
fn exit_ok_stops_the_app_successfully() {
    let out = runtime()
        .run_bytes(manifest("\"log\""), &component("exit.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(logs(&out), ["antes"]);
}

#[test]
fn exit_with_code_is_an_error() {
    let out = runtime()
        .run_bytes(manifest(""), &component("exitcode.wat"))
        .unwrap();
    assert_eq!(out.result, Err("o app saiu com código 3".into()));
}

#[test]
fn pollables_are_refused() {
    let err = runtime()
        .run_bytes(manifest(""), &component("pollable.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("pollables"), "{err:#}");
}

#[test]
fn extra_arguments_follow_the_app_name() {
    let mut rt = runtime();
    rt.args = vec!["--verbose".into()];
    // args[0] continua sendo o nome do app.
    let out = rt
        .run_bytes(manifest("\"log\""), &component("wasi.wat"))
        .unwrap();
    assert_eq!(logs(&out)[0], "conf-a1c");
}
