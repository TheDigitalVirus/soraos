//! Autotestes executados no boot e reportados como gates.
//!
//! Cada função cobre uma fase e só emite `gate::pass/fail`.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use x86_64::VirtAddr;

use crate::arch::apic;
use crate::mm::paging;
use crate::sched::{self, stack, workqueue};
use crate::{gate, kprintln};

// --- C1 -----------------------------------------------------------------------

pub fn heap() {
    let b = Box::new(0x5052_u64);
    let mut v: Vec<u64> = Vec::new();
    for i in 0..10_000 {
        v.push(i);
    }
    // 1 MiB de uma vez: força o heap a usar várias páginas.
    let big = alloc::vec![0xA5_u8; 1024 * 1024];
    let ok = *b == 0x5052
        && v.iter().sum::<u64>() == 10_000 * 9_999 / 2
        && big.iter().all(|&x| x == 0xA5);
    drop(big);
    if ok {
        gate::pass("MM heap");
    } else {
        gate::fail("MM heap", "conteúdo incorreto após alocação");
    }
}

// --- C2 -----------------------------------------------------------------------

/// Roda com o escalonador inicializado e interrupções ligadas.
pub fn c2() {
    calibration();
    timer();
    sleep();
    preempt_guard_reap();
    work_queue();
}

fn calibration() {
    let per_tick = apic::counts_per_tick() as u64;
    let bus_mhz = per_tick * apic::HZ * 16 / 1_000_000;
    kprintln!(
        "timer: {per_tick} contagens/tick ({} Hz), barramento do LAPIC ~{bus_mhz} MHz",
        apic::HZ
    );
    if per_tick > 0 {
        gate::pass("APIC calibrated");
    } else {
        gate::fail("APIC calibrated", "sem contagens por tick");
    }
}

fn timer() {
    if apic::wait_ticks(5, 2_000_000_000) {
        gate::pass("APIC timer");
    } else {
        gate::fail("APIC timer", "nenhum tick do timer LAPIC");
    }
}

fn sleep() {
    let t0 = apic::ticks();
    sched::sleep_ticks(10);
    let elapsed = apic::ticks() - t0;
    if elapsed >= 10 {
        gate::pass("SCHED sleep");
    } else {
        gate::fail("SCHED sleep", "acordou antes do prazo");
    }
}

static STOP: AtomicBool = AtomicBool::new(false);
static COUNT_A: AtomicU64 = AtomicU64::new(0);
static COUNT_B: AtomicU64 = AtomicU64::new(0);

/// Tarefas que nunca cedem a CPU: só progridem juntas se houver preempção.
fn spin_a() {
    while !STOP.load(Ordering::Relaxed) {
        COUNT_A.fetch_add(1, Ordering::Relaxed);
    }
}

fn spin_b() {
    while !STOP.load(Ordering::Relaxed) {
        COUNT_B.fetch_add(1, Ordering::Relaxed);
    }
}

fn preempt_guard_reap() {
    let (Ok(a), Ok(b)) = (
        sched::spawn("spin-a", spin_a),
        sched::spawn("spin-b", spin_b),
    ) else {
        gate::fail("SCHED preempt", "não foi possível criar as tarefas");
        return;
    };

    // Guard page abaixo da pilha não mapeada; topo da pilha mapeado.
    let guard_ok = !paging::is_mapped(VirtAddr::new(stack::guard_addr(a)))
        && paging::is_mapped(VirtAddr::new(stack::top(a) - 8));
    if guard_ok {
        gate::pass("STACK guard");
    } else {
        gate::fail("STACK guard", "guard page mapeada ou pilha ausente");
    }

    let switches_before = sched::switches();
    sched::sleep_ticks(20);
    let (ca, cb) = (
        COUNT_A.load(Ordering::Relaxed),
        COUNT_B.load(Ordering::Relaxed),
    );
    let switches = sched::switches() - switches_before;
    kprintln!("sched: spin-a={ca} spin-b={cb}, {switches} trocas de contexto em 20 ticks");
    if ca > 0 && cb > 0 && switches >= 4 {
        gate::pass("SCHED preempt");
    } else {
        gate::fail(
            "SCHED preempt",
            "tarefas que não cedem a CPU não progrediram juntas",
        );
    }

    // Termina as tarefas e espera a `idle` liberar as pilhas.
    let reaped_before = sched::reaped();
    STOP.store(true, Ordering::Relaxed);
    let mut ok = false;
    for _ in 0..100 {
        sched::sleep_ticks(1);
        if sched::reaped() - reaped_before >= 2 && !sched::exists(a) && !sched::exists(b) {
            ok = true;
            break;
        }
    }
    let unmapped = !paging::is_mapped(VirtAddr::new(stack::top(a) - 8))
        && !paging::is_mapped(VirtAddr::new(stack::top(b) - 8));
    if ok && unmapped {
        gate::pass("SCHED reap");
    } else {
        gate::fail("SCHED reap", "tarefas mortas não foram liberadas");
    }
}

static WORK_SUM: AtomicU64 = AtomicU64::new(0);

fn add_work(n: u64) {
    WORK_SUM.fetch_add(n, Ordering::SeqCst);
}

fn work_queue() {
    for n in 1..=3 {
        workqueue::push(add_work, n);
    }
    sched::yield_now(); // dá a vez ao kworker, recém-acordado
    for _ in 0..50 {
        if WORK_SUM.load(Ordering::SeqCst) == 6 {
            gate::pass("WQ drain");
            return;
        }
        sched::sleep_ticks(1);
    }
    gate::fail("WQ drain", "o kworker não processou os itens");
}

// --- C3a ----------------------------------------------------------------------

/// Assinatura do disco de rascunho criado pelo `xtask`. **O kernel só escreve
/// em disco que tenha esta marca** — plataforma de resgate não pode arriscar
/// sobrescrever o disco de alguém.
const SCRATCH_MAGIC: &[u8; 8] = b"SORASCRT";

pub fn c3() {
    use crate::drivers::{pci, virtio};

    let devices = pci::init();
    for d in &devices {
        kprintln!(
            "  pci {} {:04x}:{:04x} {}",
            d.df,
            d.info.vendor_id,
            d.info.device_id,
            pci::class_name(d.info.class, d.info.subclass)
        );
    }
    if devices.is_empty() {
        gate::fail("PCI enum", "nenhum dispositivo PCI");
        return;
    }
    gate::pass("PCI enum");

    let s = virtio::probe(&devices);
    if s.failed > 0 {
        kprintln!(
            "[virtio] {} dispositivo(s) falharam ao inicializar",
            s.failed
        );
    }
    if s.blk >= 2 {
        gate::pass("VIRTIO blk");
    } else {
        gate::fail(
            "VIRTIO blk",
            "esperados 2 discos virtio (sysimg + rascunho)",
        );
    }
    if s.mac.is_some() {
        gate::pass("NET virtio");
    } else {
        gate::fail("NET virtio", "placa virtio-net não inicializada");
    }
    if s.input > 0 {
        gate::pass("INPUT virtio");
    } else {
        gate::fail("INPUT virtio", "nenhum dispositivo virtio-input");
    }

    blk_rw();
    sysimg();
}

fn blk_rw() {
    use crate::drivers::virtio::{BLK, SECTOR};

    let mut blk = BLK.lock();
    let mut header = [0u8; SECTOR];
    let scratch = (0..blk.len())
        .find(|&i| blk[i].dev.read_blocks(0, &mut header).is_ok() && &header[..8] == SCRATCH_MAGIC);
    let Some(d) = scratch.map(|i| &mut blk[i]) else {
        gate::fail("BLK rw", "disco de rascunho (SORASCRT) não encontrado");
        return;
    };
    kprintln!("blk: disco de rascunho em {}", d.df);

    let seed = apic::ticks() as u8;
    let pattern: [u8; SECTOR] = core::array::from_fn(|i| (i as u8).wrapping_mul(31) ^ seed);
    let mut back = [0u8; SECTOR];
    let ok = d.dev.write_blocks(1, &pattern).is_ok()
        && d.dev.read_blocks(1, &mut back).is_ok()
        && back == pattern
        && d.dev.read_blocks(0, &mut header).is_ok()
        && &header[..8] == SCRATCH_MAGIC;
    if ok {
        gate::pass("BLK rw");
    } else {
        gate::fail("BLK rw", "o setor lido difere do escrito");
    }
}

fn sysimg() {
    use crate::fs::sysimg;

    match sysimg::mount() {
        Ok(n) => {
            kprintln!("sysimg: {n} arquivo(s)");
            for e in sysimg::list() {
                kprintln!("  {} ({} B)", e.path, e.len);
            }
            gate::pass("FS sysimg mount");
        }
        Err(e) => {
            gate::fail("FS sysimg mount", "imagem ausente ou corrompida");
            kprintln!("sysimg: {e:?}");
            return;
        }
    }

    match (sysimg::read("/etc/version"), sysimg::read("/etc/motd")) {
        (Ok(version), Ok(motd)) => {
            kprintln!(
                "sysimg /etc/version: {}",
                core::str::from_utf8(&version).unwrap_or("?").trim()
            );
            kprintln!(
                "{}",
                core::str::from_utf8(&motd)
                    .unwrap_or("(motd inválido)")
                    .trim_end()
            );
            gate::pass("FS sysimg verify");
        }
        (a, b) => {
            kprintln!("sysimg: version={:?} motd={:?}", a.err(), b.err());
            gate::fail("FS sysimg verify", "leitura ou hash falhou");
        }
    }
}
