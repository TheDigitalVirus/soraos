//! Self-test plumbing shared by the exception and paging tests.

/// Provokes `$vector` on purpose with `$body` (one instruction of `$skip` bytes; 0 for a trap;
/// or set `idt::RESUME` in the body) and requires the handler to have seen it exactly once.
/// `$kind` heads the report line the `BOOT x86_64` gate looks for.
macro_rules! provoke {
    ($kind:expr, $name:expr, $vector:expr, $skip:expr, $body:block) => {{
        use core::sync::atomic::Ordering::Relaxed;
        $crate::idt::SKIP.store($skip, Relaxed);
        $crate::idt::EXPECT.store($vector, Relaxed);
        let before = $crate::idt::HITS.load(Relaxed);
        $body
        $crate::idt::EXPECT.store($crate::idt::NONE, Relaxed);
        if $crate::idt::HITS.load(Relaxed) != before + 1 {
            say!("kernel: {} {} FAILED: handler not entered once", $kind, $name);
            $crate::serial::halt()
        }
        say!(
            "kernel: {} {}: ok (error {:#x})",
            $kind,
            $name,
            $crate::idt::LAST_ERROR.load(Relaxed)
        );
    }};
}
