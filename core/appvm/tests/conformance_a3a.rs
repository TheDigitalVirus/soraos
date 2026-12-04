//! Conformance A3a (`sora:app/storage`) no runtime do Core (headless).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component() -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a3a/storage.wat")).unwrap();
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
        "name = \"conf-a3a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn platform() -> Headless {
    let mut p = Headless::default();
    p.disks = vec![
        ("outro".into(), Rc::new(vec![0u8; 64 * 512])),
        ("conf".into(), Rc::new(sora_parts::conformance_image())),
    ];
    p
}

#[test]
fn reads_conformance_disk_and_reports_errors() {
    let (r, _) = run_with(
        &manifest("\"log\", \"storage\""),
        &component(),
        5_000_000,
        platform(),
    );
    let r = r.unwrap();
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "achou conf",
            "fora do disco: lba 8192",
            "disco não existe: 99",
            "quantidade inválida: 0",
            "gpt ok"
        ]
    );
}

#[test]
fn storage_without_capability_traps() {
    let (r, _) = run_with(&manifest("\"log\""), &component(), 5_000_000, platform());
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("storage"));
}
