//! Conformance U0 (fluxos padrão e código de saída) no runtime do Core (headless),
//! com as mesmas expectativas de `linux/sorad/tests/conformance_u0.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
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
        .unwrap()
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn run(file: &str, caps: &str, p: Headless) -> (sora_appvm::Report, Headless) {
    let (r, p) = run_with(&manifest(caps), &component(file), 5_000_000, p);
    (r.unwrap(), p)
}

#[test]
fn stdio_echoes_input_until_closed() {
    let mut p = Headless::default();
    p.term_input = ["abc", "de"].map(String::from).into();
    let (r, p) = run("stdio.wat", "\"term\"", p);
    assert_eq!(r.status, Status::Ok);
    assert_eq!(p.term_output, "ola\nfalha\nabc\nde\nfim\n");
}

#[test]
fn stdio_without_input() {
    let (r, p) = run("stdio.wat", "\"term\"", Headless::default());
    assert_eq!(r.status, Status::Ok);
    assert_eq!(p.term_output, "ola\nfalha\nfim\n");
}

#[test]
fn stdio_without_capability_traps() {
    let (r, _) = run("stdio.wat", "\"log\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("term"));
}

#[test]
fn wait_code_reports_numeric_exit_codes() {
    use std::rc::Rc;
    let mut p = Headless::default();
    for (name, file) in [("conf-ok0", "child_ok0.wat"), ("conf-exit3", "child_exit3.wat"), ("conf-falha", "child_falha.wat")] {
        let m = Manifest::parse(&format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []"
        ))
        .unwrap();
        p.apps.insert(name.into(), (m, Rc::new(component(file))));
    }
    let (r, _) = run("exitcode.wat", "\"log\", \"proc\"", p);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, ["ok0=0", "exit3=3", "falha=1"]);
}

#[test]
fn spawn_io_wires_child_stdio_to_pipes() {
    use std::rc::Rc;
    let mut p = Headless::default();
    let m = Manifest::parse(
        "name = \"conf-stdio\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]",
    )
    .unwrap();
    p.apps.insert("conf-stdio".into(), (m, Rc::new(component("stdio.wat"))));
    let (r, p) = run("pipe.wat", "\"log\", \"proc\", \"ipc\"", p);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, ["stdout=ola\nabc\nde\nfim\n", "stderr=falha\n", "codigo=0"]);
    assert_eq!(p.term_output, "", "nada vaza para o terminal do pai");
}

const FILES_LOGS: [&str; 8] = [
    "preopen=/data/home",
    "arquivo=olamundo",
    "tamanho=8",
    "mtime=1",
    "listagem=d",
    "renomeou=e",
    "sem-arquivo",
    "fora=proibido",
];

#[test]
fn wasi_filesystem_over_home() {
    let (r, _) = run("files.wat", "\"log\", \"fs\"", Headless::default());
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, FILES_LOGS);
}

#[test]
fn wasi_filesystem_without_capability_traps() {
    let (r, _) = run("files.wat", "\"log\"", Headless::default());
    assert_eq!(r.status, Status::CapabilityDenied("fs"));
}
