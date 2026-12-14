//! Conformance Y1 (sysinfo) no runtime do Core (headless),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_y1.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/y1").join(name)).unwrap();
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
        "name = \"conf-y1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn run(file: &str, caps: &str, p: Headless) -> (sora_appvm::Report, Headless) {
    let (r, p) = run_with(&manifest(caps), &component(file), 5_000_000, p);
    (r.unwrap(), p)
}

#[test]
fn sysinfo_tree_volume_rename_stats() {
    let (r, _) = run("sysinfo.wat", "\"log\", \"sysinfo\"", Headless::default());
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        ["raiz ok", "volume ok", "só a pasta pessoal pode ser alterada", "stats ok", "sysinfo ok"]
    );
}

#[test]
fn sysinfo_without_capability_traps() {
    let (r, _) = run("sysinfo.wat", "\"log\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("sysinfo"));
}
