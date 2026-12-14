//! Locks do kernel.
//!
//! [`IrqMutex`]: spinlock que **desliga as interrupções** enquanto está preso.
//! Obrigatório para todo lock usado tanto por tarefas do kernel (que rodam com
//! interrupções ligadas) quanto por syscalls (que rodam com elas desligadas):
//! com um spinlock comum, uma tarefa interrompida pelo timer segurando o lock
//! nunca mais volta a rodar enquanto a syscall gira esperando por ele — o
//! kernel trava em silêncio. Não use para locks segurados durante uma espera
//! (disco, sono): para esses, `try_lock` + `sched::yield_now`.

use core::ops::{Deref, DerefMut};

use spin::{Mutex, MutexGuard};
use x86_64::instructions::interrupts;

pub struct IrqMutex<T>(Mutex<T>);

pub struct IrqGuard<'a, T> {
    guard: Option<MutexGuard<'a, T>>,
    enable: bool,
}

impl<T> IrqMutex<T> {
    pub const fn new(v: T) -> Self {
        Self(Mutex::new(v))
    }

    pub fn lock(&self) -> IrqGuard<'_, T> {
        let enable = interrupts::are_enabled();
        interrupts::disable();
        IrqGuard {
            guard: Some(self.0.lock()),
            enable,
        }
    }

    pub fn try_lock(&self) -> Option<IrqGuard<'_, T>> {
        let enable = interrupts::are_enabled();
        interrupts::disable();
        match self.0.try_lock() {
            Some(g) => Some(IrqGuard {
                guard: Some(g),
                enable,
            }),
            None => {
                if enable {
                    interrupts::enable();
                }
                None
            }
        }
    }
}

impl<T> Deref for IrqGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_ref().expect("guard vivo")
    }
}

impl<T> DerefMut for IrqGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_mut().expect("guard vivo")
    }
}

impl<T> Drop for IrqGuard<'_, T> {
    fn drop(&mut self) {
        // Solta o lock antes de religar as interrupções.
        drop(self.guard.take());
        if self.enable {
            interrupts::enable();
        }
    }
}
