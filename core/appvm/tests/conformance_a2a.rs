//! Conformance A2a (terminal e arquivos) no runtime do Core (headless),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_a2a.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a2a").join(name)).unwrap();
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
        "name = \"conf-a2a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn run(file: &str, caps: &str, p: Headless) -> (sora_appvm::Report, Headless) {
    let (r, p) = run_with(&manifest(caps), &component(file), 5_000_000, p);
    (r.unwrap(), p)
}

#[test]
fn term_echoes_lines_until_eof() {
    let mut p = Headless::default();
    p.term_input = ["abc", "de"].map(String::from).into();
    let (r, p) = run("term.wat", "\"term\"", p);
    assert_eq!(r.status, Status::Ok);
    assert_eq!(p.term_output, "ola\nabc\nde\nfim\n");
}

#[test]
fn term_without_input() {
    let (_, p) = run("term.wat", "\"term\"", Headless::default());
    assert_eq!(p.term_output, "ola\nfim\n");
}

#[test]
fn fs_operations_and_errors() {
    let (r, mut p) = run("fs.wat", "\"log\", \"fs\"", Headless::default());
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "a.txt",
            "não existe: nao.txt",
            "caminho inválido: Grande?TXT",
            "pasta não está vazia: conf",
            "fs ok"
        ]
    );
    use sora_host_common::fs::Fs;
    assert!(p.fs.list("").unwrap().is_empty());
}

#[test]
fn fs_without_capability_traps() {
    let (r, _) = run("fs.wat", "\"log\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("fs"));
}
