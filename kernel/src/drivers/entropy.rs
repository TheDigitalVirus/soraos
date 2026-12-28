//! Kernel entropy source: virtio-rng when the machine has one, else the processor's own
//! generator (x86_64 RDRAND; ADR-057), so that a real PC has one. The `norng` boot argument
//! leaves the processor's out, to test the kernel failing closed.

use crate::arch::cpu;
use crate::sync::Once;

pub trait EntropySource: Send + Sync {
    /// Fills `out` with random bytes from the host; returns how many were written (sleeps).
    fn fill(&self, out: &mut [u8]) -> usize;
}

static SOURCE: Once<&'static dyn EntropySource> = Once::new();

pub fn register(s: &'static dyn EntropySource) {
    let _ = SOURCE.set(s);
}

pub fn available() -> bool {
    SOURCE.get().is_some() || processor().is_some()
}

/// Fills `out` with random bytes. Returns the number of bytes written (0 without a source).
pub fn fill(out: &mut [u8]) -> usize {
    match SOURCE.get() {
        Some(s) => s.fill(out),
        None => fill_from_processor(out),
    }
}

/// One word of the processor's generator. All zeros and all ones are refused: some
/// processors have answered with them, flagged as good, after a resume.
fn word() -> Option<u64> {
    cpu::hardware_random().filter(|&w| w != 0 && w != u64::MAX)
}

/// The processor's generator, if it may be used and gives two different words.
fn processor() -> Option<()> {
    if crate::bootargs::has("norng") {
        return None;
    }
    (word()? != word()?).then_some(())
}

/// All of `out`, or nothing of use: a caller counts the bytes.
fn fill_from_processor(out: &mut [u8]) -> usize {
    if processor().is_none() {
        return 0;
    }
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let Some(w) = word() else { return i * 8 };
        chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
    }
    out.len()
}

crate::ktest!(
    fn processor_random_source() {
        let mut a = [0u8; 61];
        let mut b = [0u8; 61];
        if processor().is_none() {
            assert_eq!(fill_from_processor(&mut a), 0);
            assert!(a.iter().all(|&x| x == 0));
            crate::kprint!("  no processor generator: skipped\n");
            return;
        }
        assert_eq!(fill_from_processor(&mut a), a.len());
        assert_eq!(fill_from_processor(&mut b), b.len());
        assert!(a != b);
        // The odd tail is filled too.
        assert!(a[56..] != [0; 5] || b[56..] != [0; 5]);
    }
);
