//! Conformance A2b (`sora:app/proc`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a2b").join(name)).unwrap();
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

/// Diretório de apps com `child` instalado.
fn apps_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sorad-a2b-{}", std::process::id()));
    let child = dir.join("child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        child.join("app.toml"),
        "name = \"child\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n",
    )
    .unwrap();
    std::fs::write(child.join("child.wasm"), component("child.wat")).unwrap();
    dir
}

#[test]
fn parent_runs_child_on_the_same_terminal() {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.term_input = Some(Vec::new());
    rt.apps_dirs = vec![apps_dir()];
    let manifest = Manifest::parse(
        "name = \"conf-a2b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"term\", \"proc\"]",
    )
    .unwrap();
    let out = rt.run_bytes(manifest, &component("parent.wat")).unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.term_output, "oi\nfim\n");
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "o app saiu com código 3",
            "app não encontrado: nada",
            "achou child"
        ]
    );
}

#[test]
fn proc_without_capability_traps() {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    let manifest = Manifest::parse(
        "name = \"conf-a2b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"term\"]",
    )
    .unwrap();
    let err = rt
        .run_bytes(manifest, &component("parent.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'proc'"), "{err:#}");
}
