//! Conformance A4b (`sora:app/wm`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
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
        .expect("componente inválido (assinatura não bate com o WIT?)")
}


fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a4b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

#[test]
fn windows_focus_and_desktop() {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    let out = rt
        .run_bytes(manifest("\"log\", \"gfx\", \"wm\""), &component("wm.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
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
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    let err = rt
        .run_bytes(manifest("\"log\", \"gfx\""), &component("wm.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'wm'"), "{err:#}");
}
