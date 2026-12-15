//! Conformance I0 (`proc.kill` e `proc.kill-pid`) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/i0").join(name)).unwrap();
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
        "name = \"conf-i0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

/// Runtime silencioso com a pasta de apps que tem o `conf-loop`.
fn runtime(test: &str) -> Runtime {
    let dir = std::env::temp_dir().join(format!("sorad-i0-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.join("conf-loop");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("app.toml"),
        "name = \"conf-loop\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []\n",
    )
    .unwrap();
    std::fs::write(d.join("conf-loop.wasm"), component("child_loop.wat")).unwrap();
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = dir.join("home");
    rt.apps_dirs = vec![dir];
    rt
}

#[test]
fn kill_stops_a_looping_child() {
    let out = runtime("kill")
        .run_bytes(manifest("\"log\", \"proc\""), &component("kill.wat"))
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["kill=ok", "unknown=ok"]);
}

#[test]
fn kill_pid_is_core_only() {
    let out = runtime("killpid")
        .run_bytes(
            manifest("\"log\", \"proc\", \"proc-admin\", \"sysinfo\""),
            &component("killpid.wat"),
        )
        .unwrap();
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(out.result, Ok(()), "{logs:?}");
    assert_eq!(logs, ["kill-pid=erro"]);
}

#[test]
fn kill_pid_without_capability_traps() {
    let err = runtime("killpid-cap")
        .run_bytes(manifest("\"log\", \"proc\", \"sysinfo\""), &component("killpid.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'proc-admin'"), "{err:#}");
}
