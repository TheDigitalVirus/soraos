//! Conformance A5 (`sora:app/webgpu`) no runtime do Core (headless).

use std::path::PathBuf;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn component(name: &str) -> Vec<u8> {
    let mut module = wat::parse_file(repo_root().join("conformance/a5").join(name)).unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(repo_root().join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .expect("componente inválido")
}

fn manifest(caps: &str) -> Manifest {
    Manifest::parse(&format!(
        "name = \"conf-a5\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
    ))
    .unwrap()
}

const EXPECTED: [&str; 6] = [
    "sem device: chame request-device",
    "erro de WGSL",
    "triângulo ok",
    "present ok",
    "draw sem set-pipeline",
    "textura destruída",
];

#[test]
fn triangle_readback_and_errors() {
    let (r, platform) = run_with(
        &manifest("\"log\", \"gfx\", \"gpu\""),
        &component("triangle.wat"),
        5_000_000,
        Headless::default(),
    );
    let r = r.unwrap();
    let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(r.status, Status::Ok, "{logs:?}");
    assert_eq!(logs, EXPECTED);
    // O `present` entregou a imagem do triângulo (BGRA8) à superfície.
    let frames = platform.surfaces.into_frames();
    let frame = frames.last().expect("um quadro apresentado");
    assert_eq!((frame.width, frame.height), (32, 32));
    let at = |x: usize, y: usize| &frame.pixels[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    assert_eq!(at(0, 0), [0, 0, 0, 255]);
    assert_ne!(at(16, 18), [0, 0, 0, 255]);
}

#[test]
fn gpu_without_capability_traps() {
    let (r, _) = run_with(
        &manifest("\"log\", \"gfx\""),
        &component("triangle.wat"),
        5_000_000,
        Headless::default(),
    );
    assert_eq!(r.unwrap().status, Status::CapabilityDenied("gpu"));
}
