//! Conformance H1 (`sora:app/handle`) no runtime do Core (headless),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_h1.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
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
        .unwrap()
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-h1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn run(file: &str, caps: &str, p: Headless) -> (sora_appvm::Report, Headless) {
    let (r, p) = run_with(&manifest(caps), &component(file), 5_000_000, p);
    (r.unwrap(), p)
}

#[test]
fn handles_rights_dup_close() {
    let (r, mut p) = run("handle.wat", "\"log\", \"fs\"", Headless::default());
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "sem o direito de gravação",
            "handle inválido",
            "caminho inválido: Grande?TXT",
            "direitos inválidos",
            "handle ok"
        ]
    );
    use sora_host_common::fs::Fs;
    assert!(p.fs.list("").unwrap().is_empty());
}

#[test]
fn handles_without_capability_trap() {
    let (r, _) = run("handle.wat", "\"log\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("fs"));
}

#[test]
fn handles_pass_through_ipc_with_reduced_rights() {
    let (r, mut p) = run("transfer.wat", "\"log\", \"fs\", \"ipc\"", Headless::default());
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
    "sem o direito de transferir",
    "direitos inválidos",
    "a próxima mensagem é um handle: use recv-handle",
    "sem o direito de gravação",
    "a próxima mensagem não é um handle: use recv",
    "transfer ok",
]
    );
    use sora_host_common::fs::Fs;
    assert!(p.fs.list("").unwrap().is_empty());
}

#[test]
fn handle_transfer_needs_ipc_and_fs() {
    let (r, _) = run("transfer.wat", "\"log\", \"fs\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("ipc"));
}

#[test]
fn handle_passes_to_a_spawned_child_with_reduced_rights() {
    use std::rc::Rc;
    let mut p = Headless::default();
    p.apps.insert(
        "xferchild".into(),
        (
            Manifest::parse(
                "name = \"xferchild\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"ipc\", \"fs\"]",
            )
            .unwrap(),
            Rc::new(component("xfer_child.wat")),
        ),
    );
    let (r, mut p) = run("xfer_parent.wat", "\"log\", \"fs\", \"ipc\", \"proc\"", p);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, ["filho leu e não gravou", "transfer 2p ok"]);
    use sora_host_common::fs::Fs;
    assert!(p.fs.list("").unwrap().is_empty());
}
