//! The registers saved on entry to the kernel, and fault decoding. The IDT and the entry stubs
//! are in `idt`.

use core::fmt;

use super::gdt;
pub use super::user::return_to_user;

/// General registers, then the frame the CPU pushes; the handler fills `cr2` in for page faults.
/// A system call builds the same frame, with vector 0x80.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub cr2: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

pub const TRAP_FRAME_SIZE: usize = core::mem::size_of::<TrapFrame>();

/// RFLAGS of a new user thread: interrupts on, the always-one bit.
const USER_RFLAGS: u64 = (1 << 9) | (1 << 1);
const PAGE_FAULT: u64 = 14;

impl TrapFrame {
    /// A frame that enters `entry` in ring 3 with stack `sp` and `rdi = arg`.
    pub fn new_user(entry: u64, sp: u64, arg: u64) -> Self {
        Self {
            rip: entry,
            rsp: sp,
            rdi: arg,
            rflags: USER_RFLAGS,
            cs: u64::from(gdt::USER_CS),
            ss: u64::from(gdt::USER_DS),
            ..Default::default()
        }
    }

    pub fn is_from_user(&self) -> bool {
        self.cs & 3 == 3
    }

    pub fn pc(&self) -> u64 {
        self.rip
    }

    pub fn set_pc(&mut self, pc: u64) {
        self.rip = pc;
    }

    /// Vector and error code, for diagnostics only.
    pub fn syndrome(&self) -> u64 {
        (self.vector << 32) | self.error
    }

    /// Syscall number (`rax`) and arguments (`rdi, rsi, rdx, r10, r8, r9`).
    pub fn syscall_args(&self) -> (u64, [u64; 6]) {
        let a = [self.rdi, self.rsi, self.rdx, self.r10, self.r8, self.r9];
        (self.rax, a)
    }

    pub fn set_syscall_result(&mut self, value: u64) {
        self.rax = value;
    }
}

/// A synchronous exception, decoded for the generic fault handlers.
#[derive(Clone, Copy, Debug)]
pub struct FaultInfo {
    pub addr: u64,
    pub memory: bool,
    pub write: bool,
    pub exec: bool,
    pub not_present: bool,
    vector: u64,
    error: u64,
}

impl FaultInfo {
    pub fn from_frame(tf: &TrapFrame) -> Self {
        let memory = tf.vector == PAGE_FAULT;
        Self {
            addr: tf.cr2,
            memory,
            write: memory && tf.error & (1 << 1) != 0,
            exec: memory && tf.error & (1 << 4) != 0,
            not_present: memory && tf.error & 1 == 0,
            vector: tf.vector,
            error: tf.error,
        }
    }

    pub fn kind(&self) -> &'static str {
        if self.error & 1 == 0 {
            "translation"
        } else {
            "permission"
        }
    }

    pub fn describe(&self) -> &'static str {
        match self.vector {
            0 => "divide error",
            1 => "debug trap",
            3 => "breakpoint",
            4 => "overflow",
            5 => "bound range exceeded",
            6 => "invalid opcode",
            7 => "device not available",
            8 => "double fault",
            11 => "segment not present",
            12 => "stack segment fault",
            13 => "general protection fault",
            16 => "x87 floating-point error",
            17 => "alignment check",
            19 => "SIMD floating-point error",
            PAGE_FAULT => "page fault",
            _ => "exception",
        }
    }
}

impl fmt::Display for TrapFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "  vector {} error {:#x}", self.vector, self.error)?;
        writeln!(
            f,
            "  RIP {:#018x}  RSP {:#018x}  CR2 {:#018x}",
            self.rip, self.rsp, self.cr2
        )?;
        writeln!(
            f,
            "  RAX {:#018x}  RBX {:#018x}  RCX {:#018x}  RDX {:#018x}",
            self.rax, self.rbx, self.rcx, self.rdx
        )?;
        writeln!(
            f,
            "  RSI {:#018x}  RDI {:#018x}  RBP {:#018x}  R8  {:#018x}",
            self.rsi, self.rdi, self.rbp, self.r8
        )?;
        writeln!(
            f,
            "  R9  {:#018x}  R10 {:#018x}  R11 {:#018x}  R12 {:#018x}",
            self.r9, self.r10, self.r11, self.r12
        )?;
        write!(
            f,
            "  R13 {:#018x}  R14 {:#018x}  R15 {:#018x}  RFLAGS {:#x}",
            self.r13, self.r14, self.r15, self.rflags
        )
    }
}
