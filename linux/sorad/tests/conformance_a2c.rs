//! Conformance A2c (teclas cruas e ANSI) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sora_host_common::keys::parse_script;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component() -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a2c/keys.wat")).unwrap();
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

fn run(script: &str) -> String {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.term_keys = Some(parse_script(script).unwrap());
    let m = Manifest::parse(
        "name = \"conf-a2c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]",
    )
    .unwrap();
    let out = rt.run_bytes(m, &component()).unwrap();
    assert_eq!(out.result, Ok(()));
    out.term_output
}

#[test]
fn keys_and_ansi_passthrough() {
    assert_eq!(run("aB<enter><up><ctrl-s><esc>"), "\x1b[2J\x1b[HaBEu^sX");
}

#[test]
fn no_keys_is_end_of_input() {
    assert_eq!(run(""), "\x1b[2J\x1b[H");
}
