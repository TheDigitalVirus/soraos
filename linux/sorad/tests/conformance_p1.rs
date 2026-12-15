//! Conformance P1 (`sora:app/pkg`) na Linux Edition: caminhos de erro iguais aos do Core e uma
//! instalação de verdade (índice e pacote assinados → `/…/apps/pkgdemo` → `proc.run`).

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn encode(mut module: Vec<u8>) -> Vec<u8> {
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

fn component(name: &str) -> Vec<u8> {
    encode(wat::parse_file(repo_root().join("conformance/p1").join(name)).unwrap())
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-p1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

const SEED: [u8; 32] = [11; 32];

fn runtime(test: &str) -> (Runtime, PathBuf) {
    let dir = std::env::temp_dir().join(format!("sorad-p1-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = dir.join("home");
    rt.pkg_dir = dir.join("pkg");
    rt.apps_dirs = vec![];
    // Editor confiável: a chave de teste.
    std::fs::create_dir_all(rt.pkg_dir.join("etc")).unwrap();
    std::fs::write(rt.pkg_dir.join("etc/pkg-keys"), format!("{}\n", sora_pkg::hex(&sora_pkg::public_key(&SEED)))).unwrap();
    (rt, dir)
}

fn logs(out: &sorad::RunOutcome) -> Vec<&str> {
    out.logs.iter().map(|(_, m)| m.as_str()).collect()
}

#[test]
fn error_paths_match_the_core() {
    let (rt, _) = runtime("errors");
    let out = rt.run_bytes(manifest("\"log\", \"pkg\""), &component("pkg.wat")).unwrap();
    assert_eq!(out.result, Ok(()), "{:?}", logs(&out));
    assert_eq!(logs(&out), ["index=erro", "install=erro", "installed=vazio", "remove=erro", "pkg ok"]);
}

#[test]
fn pkg_without_capability_traps() {
    let (rt, _) = runtime("nocap");
    let err = rt.run_bytes(manifest("\"log\""), &component("pkg.wat")).unwrap_err();
    assert!(format!("{err:#}").contains("capability 'pkg'"), "{err:#}");
}

/// Texto WAT de um app que instala `pkgdemo` com o índice e o pacote embutidos e o executa.
fn installer(index: &[u8], pkg: &[u8]) -> String {
    let esc = |b: &[u8]| b.iter().map(|x| format!("\\{x:02x}")).collect::<String>();
    format!(
        r#"(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "index" (func $index (param i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "install" (func $install (param i32 i32 i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "installed" (func $installed (param i32)))
  (import "sora:app/proc@0.2.0" "run" (func $run (param i32 i32 i32 i32 i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 40000))
  (data (i32.const 16) "pkgdemo")
  (data (i32.const 64) "tudo ok")
  (data (i32.const 80) "erro")
  (data (i32.const 1024) "{idx}")
  (data (i32.const 4096) "{pkg}")
  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p (i32.and (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
                           (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))
  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 80) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 80))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))
  (func (export "run") (result i32)
    (call $index (i32.const 1024) (i32.const {ilen}) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $install (i32.const 16) (i32.const 7) (i32.const 4096) (i32.const {plen}) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $installed (i32.const 256))
    (if (i32.eqz (i32.load (i32.const 260))) (then (return (call $fail))))
    (call $run (i32.const 16) (i32.const 7) (i32.const 8) (i32.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 7))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)"#,
        idx = esc(index),
        pkg = esc(pkg),
        ilen = index.len(),
        plen = pkg.len(),
    )
}

fn signed_repo(generation: u64, version: &str) -> (Vec<u8>, Vec<u8>) {
    let toml = format!("name = \"pkgdemo\"\nversion = \"{version}\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n");
    let pkg = sora_pkg::build(&toml, &component("pkgdemo.wat"), &SEED);
    let idx = sora_pkg::build_index("stable", generation, &[("pkgdemo", version, "pkgdemo.sorapkg", &pkg)], &SEED);
    (idx, pkg)
}

#[test]
fn install_then_run_a_signed_package() {
    let (mut rt, dir) = runtime("install");
    rt.echo_term = false;
    let (idx, pkg) = signed_repo(1, "1.0.0");
    assert!(idx.len() < 3000 && pkg.len() < 30000, "{} {}", idx.len(), pkg.len());
    let wat = installer(&idx, &pkg);
    let app = encode(wat::parse_str(wat).unwrap());
    let out = rt
        .run_bytes(manifest("\"log\", \"pkg\", \"proc\", \"term\""), &app)
        .unwrap();
    assert_eq!(out.result, Ok(()), "{:?}", logs(&out));
    assert_eq!(logs(&out), ["tudo ok"]);
    assert!(out.term_output.contains("pkgdemo rodou"), "{:?}", out.term_output);
    let installed = dir.join("pkg/apps/pkgdemo");
    assert!(installed.join("app.toml").is_file() && installed.join("pkgdemo.wasm").is_file());
    // Segunda execução com a mesma versão: o pacote já está instalado, o instalador falha.
    let again = rt.run_bytes(manifest("\"log\", \"pkg\", \"proc\", \"term\""), &app).unwrap();
    assert!(again.result.is_err(), "reinstalar a mesma versão deveria falhar");
}

#[test]
fn untrusted_signature_installs_nothing() {
    let (rt, dir) = runtime("untrusted");
    std::fs::write(rt.pkg_dir.join("etc/pkg-keys"), "# ninguém\n").unwrap();
    let (idx, pkg) = signed_repo(1, "1.0.0");
    let app = encode(wat::parse_str(installer(&idx, &pkg)).unwrap());
    let out = rt.run_bytes(manifest("\"log\", \"pkg\", \"proc\", \"term\""), &app).unwrap();
    assert!(out.result.is_err());
    assert!(!dir.join("pkg/apps/pkgdemo").exists());
}
