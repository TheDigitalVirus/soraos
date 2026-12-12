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
    "caminho inválido: Grande?TXT",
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

const TRANSFER_LOGS: [&str; 6] = [
    "sem o direito de transferir",
    "direitos inválidos",
    "a próxima mensagem é um handle: use recv-handle",
    "sem o direito de gravação",
    "a próxima mensagem não é um handle: use recv",
    "transfer ok",
];

#[test]
fn handles_pass_through_ipc_with_reduced_rights() {
    let rt = runtime("transfer");
    let home = rt.home.clone();
    let out = rt
        .run_bytes(manifest("\"log\", \"fs\", \"ipc\""), &component("transfer.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(logs, TRANSFER_LOGS);
    assert!(!home.join("h7.txt").exists(), "o caso remove o arquivo");
}

#[test]
fn handle_transfer_needs_ipc_and_fs() {
    let err = runtime("transfer-nocap")
        .run_bytes(manifest("\"log\", \"fs\""), &component("transfer.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'ipc'"), "{err:#}");
}

#[test]
fn handle_passes_to_a_spawned_child_with_reduced_rights() {
    let mut rt = runtime("xfer2p");
    let apps = std::env::temp_dir().join(format!("sorad-h1c-{}", std::process::id()));
    let child = apps.join("xferchild");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        child.join("app.toml"),
        "name = \"xferchild\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"ipc\", \"fs\"]\n",
    )
    .unwrap();
    std::fs::write(child.join("xferchild.wasm"), component("xfer_child.wat")).unwrap();
    rt.apps_dirs = vec![apps];
    let home = rt.home.clone();
    let out = rt
        .run_bytes(
            manifest("\"log\", \"fs\", \"ipc\", \"proc\""),
            &component("xfer_parent.wat"),
        )
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["filho leu e não gravou", "transfer 2p ok"]);
    assert!(!home.join("h8.txt").exists());
}
