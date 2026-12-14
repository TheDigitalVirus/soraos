//! Conformance A4b (`sora:app/wm`) no runtime do Core (headless).

use std::path::PathBuf;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a4b").join(name)).unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(repo_root().join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .expect("componente inválido")
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a4b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

#[test]
fn windows_focus_and_desktop() {
    let (r, _) = run_with(
        &manifest("\"log\", \"gfx\", \"wm\""),
        &component("wm.wat"),
        5_000_000,
        Headless::default(),
    );
    let r = r.unwrap();
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(
        logs,
        [
            "a área de trabalho já existe",
            "1 janela: janela",
            "foco ok",
            "janela inexistente: 9999",
            "0 janelas"
        ]
    );
}

#[test]
fn wm_without_capability_traps() {
    let (r, _) = run_with(
        &manifest("\"log\", \"gfx\""),
        &component("wm.wat"),
        5_000_000,
        Headless::default(),
    );
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("wm"));
}
