//! Conformance A1 no runtime do Core (plataforma headless), com as mesmas
//! expectativas de `linux/sorad/tests/conformance_a1.rs`.

use std::path::{Path, PathBuf};

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use sora_host_common::gfx::{EventKind, InputEvent};
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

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
        .unwrap()
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

#[test]
fn draw_presents_known_pixels() {
    let (r, platform) = run_with(
        &manifest("\"log\", \"gfx\""),
        &component("draw.wat"),
        1_000_000,
        Headless::default(),
    );
    let r = r.unwrap();
    assert_eq!(r.status, Status::Ok);
    assert_eq!(r.logs[0].1, "desenhado");
    let frames = platform.into_frames();
    let f = &frames[0];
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
fn draw_without_gfx_capability_is_denied() {
    let (r, _) = run_with(
        &manifest("\"log\""),
        &component("draw.wat"),
        1_000_000,
        Headless::default(),
    );
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("gfx"));
}

#[test]
fn bad_present_is_an_error_not_a_trap() {
    let (r, platform) = run_with(
        &manifest("\"gfx\""),
        &component("badpresent.wat"),
        1_000_000,
        Headless::default(),
    );
    match r.unwrap().status {
        Status::AppError(msg) => assert!(msg.contains("present com 15 bytes"), "{msg}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(platform.into_frames()[0].presents, 0);
}

#[test]
fn input_receives_queued_event() {
    let ev = InputEvent {
        kind: EventKind::KeyDown,
        surface: 0,
        code: 42,
        x: 0,
        y: 0,
    };
    let (r, _) = run_with(
        &manifest("\"log\", \"input\""),
        &component("input.wat"),
        1_000_000,
        Headless::with_events([ev]),
    );
    let r = r.unwrap();
    assert_eq!(r.status, Status::Ok);
    assert_eq!(r.logs[0].1, "tecla 42");
}

#[test]
fn input_without_events_reports_none() {
    let (r, _) = run_with(
        &manifest("\"log\", \"input\""),
        &component("input.wat"),
        1_000_000,
        Headless::default(),
    );
    assert_eq!(r.unwrap().status, Status::AppError("sem evento".into()));
}

#[test]
fn pointer_click_with_wait() {
    let ev = InputEvent {
        kind: EventKind::PointerDown,
        surface: 1,
        code: 1,
        x: 10,
        y: 20,
    };
    let (r, _) = run_with(
        &manifest("\"log\", \"input\""),
        &component("pointer.wat"),
        1_000_000,
        Headless::with_events([ev]),
    );
    let r = r.unwrap();
    assert_eq!(r.status, Status::Ok);
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(logs, ["clique ok", "fim"]);
}
