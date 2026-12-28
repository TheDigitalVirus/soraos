//! Secondary CPU bring-up through `arch::power` (PSCI CPU_ON, or INIT-SIPI on x86_64).
//!
//! Each secondary enters the `arch` secondary entry with the MMU off, switches to the final
//! kernel page tables, then runs [`secondary_main`]: interrupt controller, timer, idle thread.
//! Disable with the `nosmp` boot argument.

use alloc::boxed::Box;
use core::time::Duration;

use crate::arch::boot::{self, SecondaryBoot};
use crate::arch::{cpu, mmu, power};
use crate::mm::kstack::KernelStack;
use crate::mm::{self, layout::DIRECT_MAP_BASE};
use crate::percpu::{self, MAX_CPUS};
use crate::sync::{Semaphore, SpinLock};
use crate::{bootargs, info, irq, platform, sched, time, warn};

/// Stack handed to each secondary (becomes its idle thread's stack).
static STACKS: SpinLock<[Option<KernelStack>; MAX_CPUS]> =
    SpinLock::new([const { None }; MAX_CPUS]);
static ONLINE_SIGNAL: Semaphore = Semaphore::new(0);

pub fn init() {
    if bootargs::has("nosmp") {
        return;
    }
    let me = cpu::hw_id();
    let mut index = 1;
    for c in platform::get().cpus.iter() {
        let mpidr = c.id;
        if mpidr == me {
            continue;
        }
        if index >= MAX_CPUS {
            warn!("smp: more than {} CPUs, ignoring the rest", MAX_CPUS);
            break;
        }
        if c.enable != power::ENABLE_METHOD {
            warn!("smp: cpu {:#x} has no supported enable-method", mpidr);
            continue;
        }
        if start_cpu(index, mpidr) {
            index += 1;
        }
    }
    if percpu::online_count() > 1 {
        info!("smp: {} CPUs online", percpu::online_count());
    }
}

fn start_cpu(index: usize, mpidr: u64) -> bool {
    let Some(stack) = KernelStack::new() else {
        return false;
    };
    let c = percpu::init_slot(index, mpidr);
    let boot = Box::new(SecondaryBoot {
        kernel_root: mm::kernel_space().hw_root(),
        stack_top: stack.top() as u64,
        percpu: c as *const _ as u64,
        cpu_index: index as u64,
    });
    STACKS.lock()[index] = Some(stack);
    let boot_va = &*boot as *const SecondaryBoot as usize;
    // The secondary reads this with its MMU (and caches) off.
    cpu::clean_dcache_to_memory(boot_va, core::mem::size_of::<SecondaryBoot>());
    let entry = mm::kernel_virt_to_phys(boot::secondary_entry_address());
    if let Err(e) = power::cpu_on(mpidr, entry as u64, (boot_va - DIRECT_MAP_BASE) as u64) {
        warn!("smp: CPU_ON({:#x}) failed: {:?}", mpidr, e);
        STACKS.lock()[index] = None;
        return false;
    }
    if !ONLINE_SIGNAL.acquire_timeout(Duration::from_secs(1)) {
        // The CPU may still come up and use `boot`; leak it rather than free it under its feet.
        core::mem::forget(boot);
        warn!("smp: cpu{} ({:#x}) did not come online", index, mpidr);
        return false;
    }
    true
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn secondary_main(index: usize) -> ! {
    let c = percpu::get(index);
    crate::arch::cpu::init_secondary_timing();
    mmu::set_user_root(mm::vm::kernel_only_root());
    irq::init_cpu();
    time::timer::init_cpu();
    let stack = STACKS.lock()[index].take();
    sched::init_cpu(c, stack);
    percpu::mark_online(c);
    ONLINE_SIGNAL.release();
    crate::debug!("smp: cpu{} online (mpidr {:#x})", index, c.hw_id());
    sched::idle_loop()
}
