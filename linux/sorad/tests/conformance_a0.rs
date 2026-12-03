//! Conformance A0 na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Compila um `.wat` de conformance em componente com o mundo `sora:app/app`.
fn component(name: &str) -> Vec<u8> {
    let wat_path = repo_root().join("conformance/a0").join(name);
    let mut module = wat::parse_file(&wat_path).expect("WAT inválido");

    let mut resolve = Resolve::default();
    let (pkg, _) = resolve
        .push_dir(repo_root().join("wit/sora-app"))
        .expect("WIT inválido");
    let world = resolve.select_world(&[pkg], Some("app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();

    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .expect("falha ao gerar componente")
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-hello\"\nversion = \"0.1.0\"\nabi = \"0.1.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt
}

#[test]
fn hello_logs_and_succeeds() {
    let out = runtime()
        .run_bytes(manifest("\"log\""), &component("hello.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let msgs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(msgs, ["hello from conformance", "conf-hello"]);
}

#[test]
fn log_without_capability_traps() {
    let err = runtime()
        .run_bytes(manifest(""), &component("hello.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("sem a capability"), "{err:#}");
}

#[test]
fn error_is_reported_not_trapped() {
    let out = runtime()
        .run_bytes(manifest(""), &component("error.wat"))
        .unwrap();
    assert_eq!(out.result, Err("boom".to_string()));
}

#[test]
fn infinite_loop_is_stopped_by_fuel() {
    let mut rt = runtime();
    rt.fuel = 100_000;
    let err = rt
        .run_bytes(manifest(""), &component("spin.wat"))
        .unwrap_err();
    assert!(
        format!("{err:?}").to_lowercase().contains("fuel"),
        "{err:?}"
    );
    // o runtime continua utilizável depois do trap
    let out = rt
        .run_bytes(manifest("\"log\""), &component("hello.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
}
