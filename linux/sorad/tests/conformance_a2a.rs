//! Conformance A2a (terminal e arquivos) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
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
        .expect("componente inválido (assinatura não bate com o WIT?)")
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a2a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// Runtime silencioso com uma pasta pessoal vazia e exclusiva do teste.
fn runtime(test: &str) -> Runtime {
    let home = std::env::temp_dir().join(format!("sorad-a2a-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = home;
    rt.term_input = Some(Vec::new());
    rt
}

#[test]
fn term_echoes_lines_until_eof() {
    let mut rt = runtime("term");
    rt.term_input = Some(vec!["abc".into(), "de".into()]);
    let out = rt
        .run_bytes(manifest("\"term\""), &component("term.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.term_output, "ola\nabc\nde\nfim\n");
}

#[test]
fn term_without_input() {
    let out = runtime("term-eof")
        .run_bytes(manifest("\"term\""), &component("term.wat"))
        .unwrap();
    assert_eq!(out.term_output, "ola\nfim\n");
}

#[test]
fn fs_operations_and_errors() {
    let rt = runtime("fs");
    let out = rt
        .run_bytes(manifest("\"log\", \"fs\""), &component("fs.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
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
    // O app limpou o que criou.
    assert_eq!(std::fs::read_dir(&rt.home).unwrap().count(), 0);
}

#[test]
fn fs_without_capability_traps() {
    let err = runtime("nofs")
        .run_bytes(manifest("\"log\""), &component("fs.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'fs'"), "{err:#}");
}
