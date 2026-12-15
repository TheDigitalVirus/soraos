//! Conformance I5c (`storage.write`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component() -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/i5c/disk-write.wat")).unwrap();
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
        "name = \"conf-i5c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// `scratch` (2048 setores, gravável) e o disco de conformance (protegido), com o `scratch` por último:
/// o app tem que procurar.
fn runtime(test: &str) -> (Runtime, PathBuf) {
    // Uma pasta por teste: eles rodam em paralelo e gravam nas imagens.
    let dir = std::env::temp_dir().join(format!("sorad-i5c-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let conf = dir.join("conf.img");
    std::fs::write(&conf, sora_parts::conformance_image()).unwrap();
    let scratch = dir.join("scratch.img");
    let mut img = vec![0u8; 2048 * 512];
    img[..8].copy_from_slice(b"SORASCRT");
    std::fs::write(&scratch, img).unwrap();
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.disks = vec![conf, scratch.clone()];
    rt.disks_rw = vec![1];
    (rt, scratch)
}

const CAPS: &str = "\"log\", \"storage\", \"disk-write\"";

#[test]
fn writes_scratch_and_refuses_the_rest() {
    let (rt, scratch) = runtime("ok");
    let out = rt.run_bytes(manifest(CAPS), &component()).unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "gravou e leu igual",
            "tamanho inválido: 100",
            "fora do disco: lba 2048",
            "disco protegido contra escrita"
        ]
    );
    // O dado foi para a imagem, e o resto dela ficou intacto.
    let img = std::fs::read(scratch).unwrap();
    assert!(img[8 * 512..10 * 512].iter().all(|&b| b == 0xA5));
    assert_eq!(&img[..8], b"SORASCRT");
    assert!(img[10 * 512..].iter().all(|&b| b == 0));
}

#[test]
fn write_without_disk_write_traps() {
    let (rt, scratch) = runtime("traps");
    let err = rt
        .run_bytes(manifest("\"log\", \"storage\""), &component())
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'disk-write'"), "{err:#}");
    assert!(std::fs::read(scratch).unwrap()[8 * 512..].iter().all(|&b| b == 0));
}

#[test]
fn disks_report_read_only_flag() {
    // Sem `--disk-rw`, nada grava: o app recebe "disco protegido" até no scratch.
    let (mut rt, scratch) = runtime("ro");
    rt.disks_rw.clear();
    let out = rt.run_bytes(manifest(CAPS), &component()).unwrap();
    assert!(out.result.is_err(), "o primeiro write deveria ter falhado");
    assert!(std::fs::read(scratch).unwrap()[8 * 512..].iter().all(|&b| b == 0));
}
