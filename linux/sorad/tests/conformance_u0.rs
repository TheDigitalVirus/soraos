//! Conformance U0 (fluxos padrão e código de saída) na Linux Edition.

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

#[test]
fn wait_code_reports_numeric_exit_codes() {
    let dir = std::env::temp_dir().join(format!("sorad-u0-apps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, file) in [("conf-ok0", "child_ok0.wat"), ("conf-exit3", "child_exit3.wat"), ("conf-falha", "child_falha.wat")] {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("app.toml"),
            format!("name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []\n"),
        )
        .unwrap();
        std::fs::write(d.join(format!("{name}.wasm")), component(file)).unwrap();
    }
    let mut rt = runtime("code");
    rt.apps_dirs = vec![dir];
    let out = rt
        .run_bytes(manifest("\"log\", \"proc\""), &component("exitcode.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["ok0=0", "exit3=3", "falha=1"]);
}

#[test]
fn spawn_io_wires_child_stdio_to_pipes() {
    let dir = std::env::temp_dir().join(format!("sorad-u0-pipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.join("conf-stdio");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("app.toml"),
        "name = \"conf-stdio\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n",
    )
    .unwrap();
    std::fs::write(d.join("conf-stdio.wasm"), component("stdio.wat")).unwrap();
    let mut rt = runtime("pipe");
    rt.apps_dirs = vec![dir];
    let out = rt
        .run_bytes(manifest("\"log\", \"proc\", \"ipc\""), &component("pipe.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["stdout=ola\nabc\nde\nfim\n", "stderr=falha\n", "codigo=0"]);
    assert_eq!(out.term_output, "", "nada vaza para o terminal do pai");
}

#[test]
fn sixteen_mib_flow_through_a_pipe() {
    let dir = std::env::temp_dir().join(format!("sorad-u0-flood-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.join("conf-flood");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("app.toml"),
        "name = \"conf-flood\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n",
    )
    .unwrap();
    std::fs::write(d.join("conf-flood.wasm"), component("flood.wat")).unwrap();
    let mut rt = runtime("flood");
    rt.apps_dirs = vec![dir];
    let t = std::time::Instant::now();
    let out = rt
        .run_bytes(manifest("\"log\", \"proc\", \"ipc\""), &component("pipe_perf.wat"))
        .unwrap();
    eprintln!("[perf] pipe 16 MiB na Linux Edition (debug): {:?}", t.elapsed());
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["pipe=16777216"]);
}

#[test]
fn wasi_filesystem_over_home() {
    let out = runtime("files")
        .run_bytes(manifest("\"log\", \"fs\""), &component("files.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(
        logs,
        [
            "preopen=/data/home",
            "arquivo=olamundo",
            "tamanho=8",
            "mtime=1",
            "listagem=d",
            "renomeou=e",
            "sem-arquivo",
            "fora=proibido"
        ]
    );
}

#[test]
fn wasi_filesystem_without_capability_traps() {
    let err = runtime("filescap")
        .run_bytes(manifest("\"log\""), &component("files.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'fs'"), "{err:#}");
}
