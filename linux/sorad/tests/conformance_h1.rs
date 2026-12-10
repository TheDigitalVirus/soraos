//! Conformance H1 (`sora:app/handle`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/h1").join(name)).unwrap();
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
        "name = \"conf-h1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// Runtime silencioso com uma pasta pessoal vazia e exclusiva do teste.
fn runtime(test: &str) -> Runtime {
    let home = std::env::temp_dir().join(format!("sorad-h1-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = home;
    rt.term_input = Some(Vec::new());
    rt
}

const LOGS: [&str; 5] = [
    "sem o direito de gravação",
    "handle inválido",
    "caminho inválido: Grande.TXT",
    "direitos inválidos",
    "handle ok",
];

#[test]
fn handles_rights_dup_close() {
    let rt = runtime("handle");
    let home = rt.home.clone();
    let out = rt
        .run_bytes(manifest("\"log\", \"fs\""), &component("handle.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(logs, LOGS);
    assert!(!home.join("h6.txt").exists(), "o caso remove o arquivo");
}

#[test]
fn handles_without_capability_trap() {
    let err = runtime("handle-nocap")
        .run_bytes(manifest("\"log\""), &component("handle.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'fs'"), "{err:#}");
}
