//! Conformance A2b (`sora:app/proc`) no runtime do Core (headless), com as
//! mesmas expectativas de `linux/sorad/tests/conformance_a2b.rs`.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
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
        .unwrap()
}

fn manifest(name: &str, caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn platform() -> Headless {
    let mut p = Headless::default();
    p.apps.insert(
        "child".into(),
        (
            manifest("child", "\"term\""),
            Rc::new(component("child.wat")),
        ),
    );
    p
}

#[test]
fn parent_runs_child_on_the_same_terminal() {
    let (r, p) = run_with(
        &manifest("conf-a2b", "\"log\", \"term\", \"proc\""),
        &component("parent.wat"),
        5_000_000,
        platform(),
    );
    let r = r.unwrap();
    assert_eq!(r.status, Status::Ok);
    assert_eq!(p.term_output, "oi\nfim\n");
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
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
    let (r, _) = run_with(
        &manifest("conf-a2b", "\"log\", \"term\""),
        &component("parent.wat"),
        5_000_000,
        platform(),
    );
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("proc"));
}
