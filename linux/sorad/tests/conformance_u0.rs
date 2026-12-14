//! Conformance A2a (fluxos padrão) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/u0").join(name)).unwrap();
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
        "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// Runtime silencioso com uma pasta pessoal vazia e exclusiva do teste.
fn runtime(test: &str) -> Runtime {
    let home = std::env::temp_dir().join(format!("sorad-u0-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = home;
    rt.term_input = Some(Vec::new());
    rt
}

#[test]
fn stdio_echoes_input_until_closed() {
    let mut rt = runtime("echo");
    rt.term_input = Some(vec!["abc".into(), "de".into()]);
    let out = rt.run_bytes(manifest("\"term\""), &component("stdio.wat")).unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.term_output, "ola\nfalha\nabc\nde\nfim\n");
}

#[test]
fn stdio_without_input() {
    let out = runtime("eof").run_bytes(manifest("\"term\""), &component("stdio.wat")).unwrap();
    assert_eq!(out.term_output, "ola\nfalha\nfim\n");
}

#[test]
fn stdio_without_capability_traps() {
    let err = runtime("cap")
        .run_bytes(manifest("\"log\""), &component("stdio.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'term'"), "{err:#}");
}
