/// Callee-saved registers of a switched-out thread.
#[repr(C)]
#[derive(Default, Debug)]
pub struct Context {
    pub rbx: u64,
    pub rbp: u64,
    pub r12_r15: [u64; 4],
    pub rsp: u64,
    /// User TLS base, switched with the thread.
    pub fs_base: u64,
}

impl Context {
    pub fn new_thread(_stack_top: usize, _arg0: usize, _arg1: usize) -> Self {
        missing!("thread context")
    }
}

/// # Safety
/// As on aarch64: IRQs masked, `prev` the running context, `next` a saved or new one.
pub unsafe fn switch(_prev: *mut Context, _next: *const Context) {
    missing!("context switch")
}
