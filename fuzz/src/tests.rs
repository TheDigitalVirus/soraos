//! Fuzzing curto no `cargo test` (regressão) e conferências do harness.

use super::*;

/// Iterações por alvo no `cargo test` (o `cargo xtask fuzz` roda muito mais).
const TEST_ITERS: u64 = 300;

fn check(target: Target) {
    let seeds = Seeds::new();
    let s = run(target, &seeds, TEST_ITERS, 0x5EED_C10F);
    assert!(
        s.findings.is_empty(),
        "achados em {}: {:#?}",
        target.name(),
        s.findings
    );
}

#[test]
fn fuzz_fat32() {
    check(Target::Fat32);
}
#[test]
fn fuzz_ext4() {
    check(Target::Ext4);
}
#[test]
fn fuzz_ext2() {
    check(Target::Ext2);
}
#[test]
fn fuzz_ntfs() {
    check(Target::Ntfs);
}
#[test]
fn fuzz_parts() {
    check(Target::Parts);
}
#[test]
fn fuzz_sysimg() {
    check(Target::Sysimg);
}
#[test]
fn fuzz_elf() {
    check(Target::Elf);
}
#[test]
fn fuzz_manifest() {
    check(Target::Manifest);
}
#[test]
fn fuzz_wire() {
    check(Target::Wire);
}
#[test]
fn fuzz_wasm() {
    check(Target::Wasm);
}
#[test]
fn fuzz_flate() {
    check(Target::Flate);
}
#[test]
fn fuzz_tar() {
    check(Target::Tar);
}
#[test]
fn fuzz_zip() {
    check(Target::Zip);
    check(Target::Roots);
}
#[test]
fn fuzz_keys() {
    check(Target::Keys);
}
#[test]
fn fuzz_ipc() {
    check(Target::Ipc);
}
#[test]
fn fuzz_wm() {
    check(Target::Wm);
}
#[test]
fn fuzz_gpu() {
    check(Target::Gpu);
}

/// As sementes são válidas: sem mutação, cada parser aceita a sua.
#[test]
fn seeds_are_valid() {
    let s = Seeds::new();
    let start = sora_fat32::testimg::PART_START;
    let mut d = Overlay::new(&s.fat32);
    assert!(
        sora_fat32::Fat32::mount(Part {
            disk: &mut d,
            start
        })
        .is_ok()
    );
    for img in [&s.ext4, &s.ext2] {
        let mut d = Overlay::new(img);
        assert!(
            sora_ext4::Ext4::mount(Part {
                disk: &mut d,
                start: 0
            })
            .is_ok()
        );
    }
    let mut d = Overlay::new(&s.ntfs);
    assert!(
        sora_ntfs::Ntfs::mount(Part {
            disk: &mut d,
            start: 0
        })
        .is_ok()
    );
    let (index, count) = &s.sysimg;
    assert_eq!(sysimg_index::parse_index(index, *count).unwrap().len(), 6);
    for f in &s.elf {
        let img = elf::load(f, 4096).expect("ELF sintético carrega");
        // A realocação somou USER_CODE ao ponteiro dos dados.
        let at = 0x2000;
        let v = u64::from_le_bytes(img.bytes[at..at + 8].try_into().unwrap());
        assert_eq!(v, USER_CODE + 0x1000);
    }
    for m in &s.manifests {
        sora_host_common::Manifest::parse(m).expect("manifesto semente");
    }
    for w in &s.wire_inputs {
        assert!(sora_appvm::wire::decode_input(w).is_some());
    }
    for w in &s.wire_outcomes {
        assert!(sora_appvm::wire::decode_outcome(w).is_some());
    }
    for w in &s.wasm {
        assert!(sora_appvm::main_module(w).is_ok());
    }
    for src in WGSL_SEEDS {
        let mut d = sora_gpu::Device::new();
        let sh = d.create_shader(src).expect("WGSL semente");
        let state = sora_gpu::PipelineState {
            format: sora_gpu::Format::Rgba8Unorm,
            topology: sora_gpu::Topology::TriangleList,
            cull: sora_gpu::Cull::None,
            front_ccw: true,
            depth: None,
            blend: false,
        };
        d.create_pipeline(sh, "vs", "fs", &[], &[], state)
            .expect("pipeline semente");
    }
}

/// Os valores copiados para o ELF batem com os do kernel.
#[test]
fn kernel_constants() {
    let src = include_str!("../../kernel/src/process/mod.rs");
    assert!(src.contains("pub const USER_START: u64 = 0x0000_0080_0000_0000;"));
    assert!(src.contains("pub const USER_CODE: u64 = USER_START;"));
    assert!(src.contains("pub const USER_HEAP_START: u64 = 0x0000_00A0_0000_0000;"));
}

/// Mesma semente e iteração = mesma entrada.
#[test]
fn deterministic() {
    let mut a = Rng::new(1, 2);
    let mut b = Rng::new(1, 2);
    for _ in 0..100 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
    let seed: Vec<u8> = (0..4096).map(|i| i as u8).collect();
    let (mut x, mut y) = (seed.clone(), seed.clone());
    mutate(&mut Rng::new(9, 9), &mut x, &[1, 3]);
    mutate(&mut Rng::new(9, 9), &mut y, &[1, 3]);
    assert_eq!(x, y);
    assert_ne!(x, seed);
}
