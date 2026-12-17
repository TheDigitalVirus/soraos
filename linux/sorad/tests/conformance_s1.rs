//! Conformance S1 (preferências) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/s1").join(name)).unwrap();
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
        "name = \"conf-s1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// Runtime silencioso com um arquivo de preferências exclusivo do teste.
fn runtime(test: &str) -> (Runtime, PathBuf) {
    let file = std::env::temp_dir().join(format!("sorad-s1-{}-{test}.cfg", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.settings_file = file.clone();
    (rt, file)
}

#[test]
fn settings_get_set_and_errors() {
    let (rt, file) = runtime("main");
    let out = rt
        .run_bytes(manifest("\"log\", \"settings\""), &component("settings.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(
        logs,
        [
            "theme=dark",
            "theme=light",
            "layout=us",
            "tema inválido: azul (use dark ou light)",
            "preferência desconhecida: zoom",
            "vazio",
            "settings ok"
        ]
    );
    // O caso devolve o tema ao padrão e a preferência fica gravada em disco.
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("theme=dark"), "{saved}");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn settings_persist_between_runs() {
    let (rt, file) = runtime("persist");
    std::fs::write(&file, "theme=light\nlayout=br-abnt2\nutc-offset=-180\n").unwrap();
    // Começa em `light`: o caso espera `dark`, então o primeiro `get` já falha.
    let out = rt
        .run_bytes(manifest("\"log\", \"settings\""), &component("settings.wat"))
        .unwrap();
    assert_eq!(out.result, Err("falhou".to_string()));
    let _ = std::fs::remove_file(&file);
}

#[test]
fn settings_without_capability_traps() {
    let (rt, _) = runtime("denied");
    let err = rt
        .run_bytes(manifest("\"log\""), &component("settings.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'settings'"), "{err:#}");
}
