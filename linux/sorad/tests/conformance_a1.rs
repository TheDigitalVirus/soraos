//! Conformance A1 (superfícies e entrada) na Linux Edition.

use std::path::{Path, PathBuf};

use sora_host_common::Manifest;
use sorad::{Event, EventKind, Runtime};
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// WAT → componente com o mundo `sora:app/gui-app`.
fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a1").join(name)).unwrap();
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
        "name = \"conf-a1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt
}

#[test]
fn draw_presents_known_pixels() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"gfx\""), &component("draw.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.logs.len(), 1);
    assert_eq!(out.logs[0].1, "desenhado");
    let f = &out.frames[0];
    assert_eq!(
        (f.surface, f.title.as_str(), f.width, f.height, f.presents),
        (1, "conf-a1", 2, 2, 1)
    );
    assert_eq!(
        f.pixels,
        [
            0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255
        ]
    );
}

#[test]
fn draw_without_gfx_capability_traps() {
    let err = runtime()
        .run_bytes(manifest("\"log\""), &component("draw.wat"))
        .unwrap_err();
    assert!(format!("{err:#}").contains("capability 'gfx'"), "{err:#}");
}

#[test]
fn bad_present_is_an_error_not_a_trap() {
    let out = runtime()
        .run_bytes(manifest("\"gfx\""), &component("badpresent.wat"))
        .unwrap();
    let msg = out.result.unwrap_err();
    assert!(msg.contains("present com 15 bytes"), "{msg}");
    assert_eq!(out.frames[0].presents, 0);
}

#[test]
fn input_receives_queued_event() {
    let ev = Event {
        kind: EventKind::KeyDown,
        surface: 0,
        code: 42,
        x: 0,
        y: 0,
    };
    let out = runtime()
        .run_with_events(
            manifest("\"log\", \"input\""),
            &component("input.wat"),
            vec![ev],
        )
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.logs[0].1, "tecla 42");
}

#[test]
fn input_without_events_reports_none() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"input\""), &component("input.wat"))
        .unwrap();
    assert_eq!(out.result, Err("sem evento".to_string()));
}

#[test]
fn pointer_click_with_wait() {
    let ev = Event {
        kind: EventKind::PointerDown,
        surface: 1,
        code: 1,
        x: 10,
        y: 20,
    };
    let out = runtime()
        .run_with_events(
            manifest("\"log\", \"input\""),
            &component("pointer.wat"),
            vec![ev],
        )
        .unwrap();
    assert_eq!(out.result, Ok(()));
    let logs: Vec<&str> = out.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(logs, ["clique ok", "fim"]);
}

#[test]
fn swapchain_double_buffer_and_release() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"gfx\""), &component("swap.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.logs[0].1, "swap");
    let f = &out.frames[0];
    assert_eq!((f.width, f.height, f.presents), (2, 2, 2));
    assert_eq!(
        f.pixels,
        [
            0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255
        ]
    );
}

#[test]
fn fences_hold_frame_and_release_follows() {
    let out = runtime()
        .run_bytes(manifest("\"log\", \"gfx\""), &component("fence.wat"))
        .unwrap();
    assert_eq!(out.result, Ok(()));
    assert_eq!(out.logs[0].1, "fence");
    let f = &out.frames[0];
    assert_eq!((f.width, f.height, f.presents), (2, 2, 2));
}
