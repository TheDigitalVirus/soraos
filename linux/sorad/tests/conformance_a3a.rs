//! Conformance A3a (`sora:app/storage`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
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

/// Um disco qualquer antes do de conformance, para o app ter que procurar.
fn runtime() -> Runtime {
    let dir = std::env::temp_dir().join(format!("sorad-a3a-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("outro.img");
    std::fs::write(&other, vec![0u8; 64 * 512]).unwrap();
    let conf = dir.join("conf.img");
    std::fs::write(&conf, sora_parts::conformance_image()).unwrap();
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.disks = vec![other, conf];
    rt
}

#[test]
fn reads_conformance_disk_and_reports_errors() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"storage\""), &component())
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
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
    let err = runtime()
        .run_bytes(manifest("\"log\""), &component())
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("capability 'storage'"),
        "{err:#}"
    );
}
