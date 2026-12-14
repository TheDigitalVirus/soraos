//! Conformance A0 no runtime do Core (mesmos componentes da Linux Edition).

use std::path::{Path, PathBuf};

use sora_appvm::{Level, LoadError, Status, main_module, run};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Mesmo procedimento do teste do `sorad`: WAT → componente com `sora:app`.
fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a0").join(name)).unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(repo_root().join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("app")).unwrap();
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
        "name = \"conf-hello\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

#[test]
fn extracts_main_module_from_component() {
    let c = component("hello.wat");
    assert_eq!(&c[4..8], &[0x0d, 0x00, 0x01, 0x00], "é um componente");
    let m = main_module(&c).unwrap();
    assert_eq!(&m[4..8], &[1, 0, 0, 0], "é um módulo core");
}

#[test]
fn hello_logs_and_succeeds() {
    let r = run(&manifest("\"log\""), &component("hello.wat"), 1_000_000).unwrap();
    assert_eq!(r.status, Status::Ok);
    let msgs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(msgs, ["hello from conformance", "conf-hello"]);
    assert_eq!(r.logs[0].0, Level::Info);
}

#[test]
fn log_without_capability_is_denied() {
    let r = run(&manifest(""), &component("hello.wat"), 1_000_000).unwrap();
    assert_eq!(r.status, Status::CapabilityDenied("log"));
}

#[test]
fn error_is_reported() {
    let r = run(&manifest(""), &component("error.wat"), 1_000_000).unwrap();
    assert_eq!(r.status, Status::AppError("boom".into()));
}

#[test]
fn infinite_loop_is_stopped_by_fuel() {
    let r = run(&manifest(""), &component("spin.wat"), 100_000).unwrap();
    assert_eq!(r.status, Status::FuelExhausted);
}

#[test]
fn rejects_garbage() {
    assert!(matches!(
        run(&manifest(""), b"nada", 10),
        Err(LoadError::Extract(_))
    ));
}
