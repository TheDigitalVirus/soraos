//! fpcheck: the first program built for `x86_64-unknown-sora`. It does floating point in the
//! SSE registers, across system calls that let other threads run, and on a stack the compiler
//! believes aligned to 16 bytes. Exit status 0 if every result is the expected one.
//! `cargo xtask test` runs it in the x86_64 kernel (ADR-047).

#![no_std]
#![no_main]

use core::hint::black_box;

#[cfg(not(target_feature = "sse2"))]
compile_error!("userspace is built with hardware floating point (ADR-047)");

sora_rt::entry!(main);

/// What the compiler loads and stores with the aligned SSE instructions.
#[repr(C, align(16))]
struct Lanes([f32; 4]);

#[inline(never)]
fn stack_is_aligned() -> bool {
    let lanes = Lanes([0.0; 4]);
    (black_box(&lanes) as *const Lanes as usize).is_multiple_of(16)
}

fn main() -> i32 {
    if !stack_is_aligned() {
        sora_rt::println!("fpcheck: FAILED: misaligned stack");
        return 1;
    }
    let mut lanes = black_box(Lanes([1.0, 2.0, 3.0, 4.0]));
    let mut series = 0.0_f64;
    for i in 1..=1000_u32 {
        let x = f64::from(black_box(i));
        series += black_box(x * x) / x / 2.0;
        for v in &mut lanes.0 {
            *v += 0.5;
        }
        if i % 100 == 0 {
            sora_rt::sys::thread_yield();
        }
    }
    // 1000 * 1001 / 4, and 500 added to each lane: exact in binary.
    let lanes = black_box(lanes).0;
    if series != 250_250.0 || lanes != [501.0, 502.0, 503.0, 504.0] {
        sora_rt::println!("fpcheck: FAILED: series {series}, lanes {lanes:?}");
        return 2;
    }
    sora_rt::println!("fpcheck: ok (series {series}, lanes {lanes:?})");
    0
}
