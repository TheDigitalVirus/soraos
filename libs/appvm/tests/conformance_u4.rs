//! Conformance U4 (`sora:app/net`, ADR-032) no runtime do Core (headless, loopback em memória),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_u4.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/u4").join(name)).unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(repo_root().join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default().module(&module).unwrap().validate(true).encode().unwrap()
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-u4\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

#[test]
fn net_over_loopback() {
    let (r, _) = run_with(&manifest("\"log\", \"net\""), &component("net.wat"), 5_000_000, Headless::default());
    let r = r.unwrap();
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, ["ola", "pong!", "eof", "udp", "127.0.0.1", "recusada"]);
}

#[test]
fn net_without_capability_traps() {
    let (r, _) = run_with(&manifest("\"log\""), &component("net.wat"), 5_000_000, Headless::default());
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("net"));
}
