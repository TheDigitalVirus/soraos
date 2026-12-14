//! Work queue: trabalho adiado ("bottom halves").
//!
//! Handlers de IRQ devem fazer o mínimo; o resto vai para cá e roda na tarefa
//! `kworker`, com interrupções ligadas. A fila é fixa (sem alocação) e pode
//! receber itens de IRQs e de tarefas.

use core::sync::atomic::{AtomicUsize, Ordering};

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use super::TaskId;

const CAPACITY: usize = 256;

#[derive(Clone, Copy)]
pub struct Work {
    pub func: fn(u64),
    pub arg: u64,
}

struct Ring {
    items: [Option<Work>; CAPACITY],
    head: usize,
    len: usize,
}

static RING: Mutex<Ring> = Mutex::new(Ring {
    items: [None; CAPACITY],
    head: 0,
    len: 0,
});

static WORKER: AtomicUsize = AtomicUsize::new(usize::MAX);
static DROPPED: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    let id: TaskId = super::spawn("kworker", worker).expect("não foi possível criar o kworker");
    WORKER.store(id, Ordering::SeqCst);
}

/// Enfileira trabalho. Seguro em IRQ. Retorna `false` se a fila estiver cheia.
pub fn push(func: fn(u64), arg: u64) -> bool {
    let ok = without_interrupts(|| {
        let mut r = RING.lock();
        if r.len == CAPACITY {
            return false;
        }
        let idx = (r.head + r.len) % CAPACITY;
        r.items[idx] = Some(Work { func, arg });
        r.len += 1;
        true
    });
    if ok {
        let w = WORKER.load(Ordering::SeqCst);
        if w != usize::MAX {
            super::wake(w);
        }
    } else {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
    ok
}

fn pop() -> Option<Work> {
    without_interrupts(|| {
        let mut r = RING.lock();
        if r.len == 0 {
            return None;
        }
        let head = r.head;
        let w = r.items[head].take();
        r.head = (head + 1) % CAPACITY;
        r.len -= 1;
        w
    })
}

fn is_empty() -> bool {
    RING.lock().len == 0
}

fn worker() {
    loop {
        while let Some(w) = pop() {
            (w.func)(w.arg);
        }
        // `block_if` testa e bloqueia com IRQs desligadas: um `push` vindo de
        // uma IRQ não pode cair entre o teste e o bloqueio.
        super::block_if(is_empty);
    }
}

#[allow(dead_code)]
pub fn dropped() -> usize {
    DROPPED.load(Ordering::Relaxed)
}
