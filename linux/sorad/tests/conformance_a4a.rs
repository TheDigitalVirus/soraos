//! Conformance A4a (`sora:app/ipc` + `proc.spawn`/`wait`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a4a").join(name)).unwrap();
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

/// Diretório de apps com `pong` instalado.
fn apps_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sorad-a4a-{}", std::process::id()));
    let pong = dir.join("pong");
    std::fs::create_dir_all(&pong).unwrap();
    std::fs::write(
        pong.join("app.toml"),
        "name = \"pong\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"ipc\"]\n",
    )
    .unwrap();
    std::fs::write(pong.join("pong.wasm"), component("pong.wat")).unwrap();
    dir
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.apps_dirs = vec![apps_dir()];
    rt
}

#[test]
fn parent_talks_to_spawned_child() {
    let manifest = Manifest::parse(
        "name = \"conf-a4a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"proc\", \"ipc\"]",
    )
    .unwrap();
    let out = runtime()
        .run_bytes(manifest, &component("parent.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(
        logs,
        [
            "recebeu pong",
            "filho terminou",
            "canal fechado",
            "ponta inválida: 2",
            "app não encontrado: nada"
        ]
    );
}

#[test]
fn ipc_without_capability_traps() {
    let manifest = Manifest::parse(
        "name = \"conf-a4a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"proc\"]",
    )
    .unwrap();
    let err = runtime()
        .run_bytes(manifest, &component("parent.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'ipc'"), "{err:#}");
}
