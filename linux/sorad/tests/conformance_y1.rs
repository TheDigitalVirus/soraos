//! Conformance Y1 (sysinfo) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/y1").join(name)).unwrap();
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
        "name = \"conf-y1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.home = std::env::temp_dir().join(format!("sorad-y1-{}", std::process::id()));
    std::fs::create_dir_all(&rt.home).unwrap();
    rt
}

#[test]
fn sysinfo_tree_volume_rename_stats() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"sysinfo\""), &component("sysinfo.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        ["raiz ok", "volume ok", "só a pasta pessoal pode ser alterada", "stats ok", "sysinfo ok"]
    );
}

#[test]
fn sysinfo_without_capability_traps() {
    let err = runtime()
        .run_bytes(manifest("\"log\""), &component("sysinfo.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'sysinfo'"), "{err:#}");
}
