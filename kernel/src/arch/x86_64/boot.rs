/// What a secondary CPU needs to start (the trampoline of `power::cpu_on` hands it over).
#[repr(C)]
pub struct SecondaryBoot {
    pub kernel_root: u64,
    pub stack_top: u64,
    pub percpu: u64,
    pub cpu_index: u64,
}

/// Address of the code a secondary CPU starts in.
pub fn secondary_entry_address() -> usize {
    missing!("secondary CPU entry")
}
