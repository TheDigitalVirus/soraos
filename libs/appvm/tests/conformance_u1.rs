//! Conformance U1 "CLI text": os utilitários de texto reais (`apps/<nome>`, compilados para
//! wasm) no runtime do Core (headless). Entrada pela linha de terminal, arquivos na pasta
//! pessoal; a saída é o que o app escreve na saída padrão (no Headless, o terminal).
//!
//! Os mesmos casos rodam no sorad (`linux/sorad/tests/conformance_u1.rs`) e no kernel
//! (`selftest::u1`, gate `CLI text`), de `conformance/u1/cli_text.txt`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use sora_host_common::fs::Fs;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static BUILD: Mutex<()> = Mutex::new(());

/// Compila `apps/<name>` (como o xtask) e devolve o componente.
fn app(name: &str) -> Vec<u8> {
    let _g = BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let root = repo_root();
    let target = root.join("target/apps-build");
    let st = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(root.join("apps").join(name).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(st.success(), "falhou compilar apps/{name}");
    let mut module = std::fs::read(
        target.join("wasm32-unknown-unknown/release").join(format!("{}.wasm", name.replace('-', "_"))),
    )
    .unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(root.join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default().module(&module).unwrap().validate(true).encode().unwrap()
}

/// Roda a ferramenta; devolve (status, saída).
fn run_tool(name: &str, args: &[&str], stdin: &[&str], files: &[(&str, &str)]) -> (Status, String) {
    let manifest = Manifest::parse(&format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\"]"
    ))
    .unwrap();
    let mut p = Headless::default();
    p.args = args.iter().map(|s| s.to_string()).collect();
    p.env = vec![("A".into(), "1".into()), ("B".into(), "dois".into())];
    p.term_input = stdin.iter().map(|s| s.to_string()).collect();
    for (path, data) in files {
        p.fs.write(path, data.as_bytes()).unwrap();
    }
    let (r, p) = run_with(&manifest, &app(name), 200_000_000, p);
    (r.unwrap().status, p.term_output)
}

fn ok(name: &str, args: &[&str], stdin: &[&str], files: &[(&str, &str)], want: &str) {
    let (st, out) = run_tool(name, args, stdin, files);
    assert_eq!(st, Status::Ok, "{name} {args:?}");
    assert_eq!(out, want, "{name} {args:?}");
}

#[test]
fn exit_codes() {
    assert_eq!(run_tool("true", &[], &[], &[]).0, Status::Ok);
    let (st, _) = run_tool("false", &[], &[], &[]);
    assert!(matches!(&st, Status::Trap(m) | Status::AppError(m) if m.contains("código 1")), "{st:?}");
}

#[test]
fn env_lists_environment() {
    ok("env", &[], &[], &[], "A=1\nB=dois\n");
}

#[test]
fn head_and_tail() {
    let t = ["1", "2", "3", "4", "5"];
    ok("head", &["-n", "2"], &t, &[], "1\n2\n");
    ok("tail", &["-n", "2"], &t, &[], "4\n5\n");
    ok("head", &["-n", "1", "a.txt"], &[], &[("a.txt", "x\ny\n")], "x\n");
}

#[test]
fn wc_cut_tr() {
    ok("wc", &[], &["um dois", "tres"], &[], " 2  3 13\n");
    ok("cut", &["-d:", "-f2"], &["a:b:c", "d:e:f"], &[], "b\ne\n");
    ok("tr", &["a-z", "A-Z"], &["ola"], &[], "OLA\n");
}

#[test]
fn sort_uniq_cksum() {
    ok("sort", &["-u"], &["b", "a", "b"], &[], "a\nb\n");
    ok("sort", &["-nr"], &["9", "10", "100"], &[], "100\n10\n9\n");
    ok("uniq", &["-c"], &["a", "a", "b"], &[], "      2 a\n      1 b\n");
    ok("cksum", &[], &["123456789"], &[], "1552147931 10\n"); // inclui o \n da linha
}

#[test]
fn grep_and_find() {
    ok("grep", &["-n", "gato"], &["um gato", "dois cães", "gatos"], &[], "1:um gato\n3:gatos\n");
    ok("grep", &["-c", "-E", "^(a|b)"], &["ab", "ca", "b"], &[], "2\n");
    ok("grep", &["-o", "[0-9]+"], &["a 12 b 345"], &[], "12\n345\n");
    let (st, _) = run_tool("grep", &["zebra"], &["gato"], &[]);
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 1")), "{st:?}");
    let (_, out) = run_tool("grep", &["busca", "a.txt"], &[], &[("a.txt", "x\nbusca\n")]);
    assert_eq!(out, "busca\n");
    let mut p = Headless::default();
    p.fs.mkdir("d").unwrap();
    p.fs.write("a.txt", b"").unwrap();
    p.fs.write("d/b.txt", b"").unwrap();
    p.fs.write("d/c.md", b"").unwrap();
    p.args = vec![".".into(), "-name".into(), "*.txt".into()];
    let manifest = Manifest::parse(
        "name = \"find\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\"]",
    )
    .unwrap();
    let (r, p) = run_with(&manifest, &app("find"), 200_000_000, p);
    assert_eq!(r.unwrap().status, Status::Ok);
    assert_eq!(p.term_output, "./a.txt\n./d/b.txt\n");
}
