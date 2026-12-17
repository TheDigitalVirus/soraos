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
/// Boot de uso real (sem gates): só o que o sistema precisa (calibração e timer do APIC); os testes
/// de sono, preempção, pilha-guarda e fila de trabalho ficam para o boot de verificação.
pub fn c2_fast() {
    calibration();
    timer();
}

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
    let guard_ok = !paging::is_mapped(VirtAddr::new(stack::guard_addr(a, stack::KERNEL_STACK)))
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

    // Discos SATA (C10a): o disco de resgate de teste fica numa controladora AHCI.
    sata(&devices);
    // NVMe (C10b): o disco de conformance da A3a fica numa controladora NVMe.
    nvme(&devices);
    // USB (C10c-1): controladora xHCI e enumeração (o pendrive de teste).
    usb(&devices);

    blk_rw();
    sysimg();

    // As leituras/escritas acima esperaram por interrupção (C5b).
    let irqs = virtio::blk_irq_count();
    kprintln!(
        "virtio: {} linha(s) de IRQ roteada(s), {irqs} IRQ(s) de disco",
        s.irq_lines
    );
    if irqs > 0 {
        gate::pass("VIRTIO irq");
    } else {
        gate::fail(
            "VIRTIO irq",
            "nenhuma interrupção de disco (I/O caiu no polling)",
        );
    }
}

fn blk_rw() {
    use crate::drivers::virtio::{self, SECTOR};

    let mut header = [0u8; SECTOR];
    let scratch = (0..virtio::disk_count()).find(|&i| {
        virtio::read_sectors(i, 0, &mut header).is_ok() && &header[..8] == SCRATCH_MAGIC
    });
    let Some(d) = scratch else {
        gate::fail("BLK rw", "disco de rascunho (SORASCRT) não encontrado");
        return;
    };
    kprintln!("blk: disco de rascunho = disco {d}");

    let seed = apic::ticks() as u8;
    let pattern: [u8; SECTOR] = core::array::from_fn(|i| (i as u8).wrapping_mul(31) ^ seed);
    let mut back = [0u8; SECTOR];
    let ok = virtio::write_sectors(d, 1, &pattern).is_ok()
        && virtio::read_sectors(d, 1, &mut back).is_ok()
        && back == pattern
        && virtio::read_sectors(d, 0, &mut header).is_ok()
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
        Ok((n, ram)) => {
            kprintln!(
                "sysimg: {n} arquivo(s), de {}",
                if ram { "ramdisk" } else { "disco virtio" }
            );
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

    // O ramdisk (a mesma imagem dentro do pendrive de boot, C11a) confere com
    // o disco: é dele que o `/sys` vem num PC de verdade.
    match sysimg::verify_ramdisk() {
        Ok(n) => {
            kprintln!(
                "sysimg: ramdisk de {} KiB confere ({n} arquivos)",
                sysimg::ramdisk().map_or(0, |r| r.len() / 1024)
            );
            gate::pass("FS sysimg ramdisk");
        }
        Err(e) => {
            kprintln!("sysimg ramdisk: {e:?}");
            gate::fail(
                "FS sysimg ramdisk",
                "o ramdisk do bootloader não confere com a sysimg",
            );
        }
    }
}

// --- C3b ----------------------------------------------------------------------

pub fn c3b() {
    use crate::fs::vfs::{self, Error};

    // /sys via VFS: leitura, listagem e recusa de escrita.
    let motd = vfs::read("/sys/etc/motd");
    let listed = vfs::list("/sys/etc").is_ok_and(|l| l.iter().any(|e| e.name == "motd"));
    let ro = vfs::write("/sys/etc/x", b"x") == Err(Error::ReadOnly);
    let nomount = vfs::read("/outro/x") == Err(Error::NoMount);
    if motd.is_ok() && listed && ro && nomount {
        gate::pass("VFS sys");
    } else {
        gate::fail("VFS sys", "leitura/listagem de /sys ou proteções falharam");
    }

    if let Err(e) = vfs::mount_data() {
        kprintln!("vfs: /data indisponível: {e:?}");
        gate::fail("FS data mount", "disco FAT32 SORADATA não encontrado");
        return;
    }
    gate::pass("FS data mount");
    crate::settings::load();
    // O disco de dados persiste entre execuções: uma execução interrompida no meio do gate de
    // Configurações deixa o layout ABNT2 salvo, e as teclas dos gates de apps saem trocadas
    // (`/` vira `0`, `|` vira `}`). Os gates sempre partem das preferências padrão.
    for (k, v) in [("theme", "dark"), ("layout", "us"), ("utc-offset", "0"), ("clock-24h", "true"), ("language", "pt-BR")] {
        let _ = crate::settings::set(k, v);
    }

    // Escrita, leitura, listagem e remoção em /data.
    let rw = (|| -> Result<bool, Error> {
        if !vfs::exists("/data/test")? {
            vfs::mkdir("/data/test")?;
        }
        let payload: alloc::vec::Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
        vfs::write("/data/test/rw.bin", &payload)?;
        let back = vfs::read("/data/test/rw.bin")?;
        let listed = vfs::list("/data/test")?
            .iter()
            .any(|e| e.name == "rw.bin" && e.size == 3000);
        vfs::remove("/data/test/rw.bin")?;
        let gone = !vfs::exists("/data/test/rw.bin")?;
        Ok(back == payload && listed && gone)
    })();
    match rw {
        Ok(true) => gate::pass("FS data rw"),
        Ok(false) => gate::fail("FS data rw", "conteúdo, listagem ou remoção incorretos"),
        Err(e) => {
            kprintln!("vfs: {e:?}");
            gate::fail("FS data rw", "erro de E/S no FAT32");
        }
    }

    // Contador de boots: prova que /data persiste entre execuções.
    let count = vfs::read("/data/boot.cnt")
        .ok()
        .and_then(|b| core::str::from_utf8(&b).ok()?.trim().parse::<u64>().ok())
        .unwrap_or(0)
        + 1;
    let text = alloc::format!("{count}\n");
    match vfs::write("/data/boot.cnt", text.as_bytes()).and_then(|_| vfs::read("/data/boot.cnt")) {
        Ok(back) if back == text.as_bytes() => {
            kprintln!("data: boot nº {count} neste disco de dados");
            gate::pass("FS data persist");
        }
        _ => gate::fail(
            "FS data persist",
            "não foi possível atualizar /data/boot.cnt",
        ),
    }
}

// --- C4 -----------------------------------------------------------------------

/// Executa um app e imprime os logs como a Linux Edition (`[app] Nível: msg`).
fn run_app(
    manifest: &sora_host_common::Manifest,
    wasm: &[u8],
    fuel: u64,
) -> Option<sora_appvm::Report> {
    match sora_appvm::run(manifest, wasm, fuel) {
        Ok(r) => {
            for (level, msg) in &r.logs {
                kprintln!("[{}] {level:?}: {msg}", manifest.name);
            }
            Some(r)
        }
        Err(e) => {
            kprintln!("[{}] não carregou: {e:?}", manifest.name);
            None
        }
    }
}

pub fn c4() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    // Conformance A0: os mesmos componentes e expectativas da Linux Edition
    // (`linux/sorad/tests/conformance_a0.rs`).
    let manifest = |caps: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"conf-hello\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido")
    };
    let load = |name: &str| vfs::read(&alloc::format!("/sys/conformance/a0/{name}")).ok();

    /// (arquivo, capabilities, fuel, verificação do resultado)
    type Case = (
        &'static str,
        &'static str,
        u64,
        fn(&sora_appvm::Report) -> bool,
    );
    let cases: [Case; 4] = [
        ("hello.wasm", "\"log\"", 1_000_000, |r| {
            r.status == Status::Ok
                && r.logs
                    .iter()
                    .map(|(_, m)| m.as_str())
                    .eq(["hello from conformance", "conf-hello"])
        }),
        ("hello.wasm", "", 1_000_000, |r| {
            r.status == Status::CapabilityDenied("log")
        }),
        ("error.wasm", "", 1_000_000, |r| {
            r.status == Status::AppError("boom".into())
        }),
        ("spin.wasm", "", 100_000, |r| {
            r.status == Status::FuelExhausted
        }),
    ];
    let mut ok = true;
    for (file, caps, fuel, check) in cases {
        let passed = load(file)
            .and_then(|wasm| run_app(&manifest(caps), &wasm, fuel))
            .is_some_and(|r| {
                let good = check(&r);
                kprintln!(
                    "conf a0: {file} caps=[{caps}] → {:?} ({} fuel)",
                    r.status,
                    r.fuel_used
                );
                good
            });
        ok &= passed;
    }
    if ok {
        gate::pass("CONF a0");
    } else {
        gate::fail(
            "CONF a0",
            "algum caso da conformance A0 divergiu da Linux Edition",
        );
    }

    // O app `hello` de verdade (Rust + sora-sdk), o mesmo `.wasm` da Linux Edition.
    let hello = vfs::read("/sys/apps/hello/app.toml")
        .ok()
        .and_then(|t| Manifest::parse(core::str::from_utf8(&t).ok()?).ok())
        .zip(vfs::read("/sys/apps/hello/hello.wasm").ok());
    let Some((manifest, wasm)) = hello else {
        gate::fail(
            "WASM hello",
            "/sys/apps/hello ausente ou manifesto inválido",
        );
        return;
    };
    match run_app(&manifest, &wasm, sora_appvm::DEFAULT_FUEL) {
        Some(r) if r.status == Status::Ok && r.logs.iter().any(|(_, m)| m.contains("Core")) => {
            kprintln!("hello: {} KiB, {} fuel", wasm.len() / 1024, r.fuel_used);
            gate::pass("WASM hello");
        }
        Some(r) => {
            kprintln!("hello: {:?}", r.status);
            gate::fail("WASM hello", "o app não terminou com sucesso no Core");
        }
        None => gate::fail("WASM hello", "o app não carregou"),
    }
}

// --- C5 -----------------------------------------------------------------------

/// Porta do servidor de eco que o `xtask` sobe no host (igual a
/// `ECHO_PORT` em `xtask/src/core.rs`). No QEMU (rede `user`), `10.0.2.2` é o host.
pub const ECHO_PORT: u16 = 47123;
const HOST: core::net::Ipv4Addr = core::net::Ipv4Addr::new(10, 0, 2, 2);

pub fn c5() {
    use crate::net;

    match net::init() {
        Ok(_) => gate::pass("NET up"),
        Err(e) => {
            kprintln!("[net] {e:?}");
            gate::fail("NET up", "virtio-net indisponível");
            return;
        }
    }

    match net::wait_configured(500) {
        Some(cfg) => {
            kprintln!("[net] endereço {} (rota {:?})", cfg.address, cfg.router);
            gate::pass("NET dhcp");
        }
        None => {
            gate::fail("NET dhcp", "nenhuma oferta DHCP em 5 s");
            return;
        }
    }

    let ping = b"SORAOS-PING\n";
    match net::tcp_exchange(HOST, ECHO_PORT, ping, ping.len(), 500) {
        Ok(reply) if reply == ping => {
            gate::pass("NET tcp echo");
            let irqs = crate::drivers::virtio::irq::count(crate::drivers::virtio::net_irq());
            kprintln!("[net] {irqs} IRQ(s) de rede");
            if irqs > 0 {
                gate::pass("NET irq");
            } else {
                gate::fail("NET irq", "nenhuma interrupção do virtio-net");
            }
        }
        Ok(reply) => {
            kprintln!("[net] eco diferente: {:?}", core::str::from_utf8(&reply));
            gate::fail("NET tcp echo", "resposta diferente do enviado");
        }
        Err(e) => {
            kprintln!("[net] tcp {HOST}:{ECHO_PORT}: {e:?}");
            gate::fail(
                "NET tcp echo",
                "sem eco do servidor do host (o xtask está rodando?)",
            );
        }
    }

    // DNS depende da internet do host: só diagnóstico, não é gate.
    match net::resolve("example.com", 300) {
        Ok(ip) => kprintln!("[net] DNS: example.com = {ip}"),
        Err(e) => kprintln!("[net] DNS indisponível ({e:?}) — normal sem internet"),
    }
}

// --- C5c ----------------------------------------------------------------------

pub fn c5c() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;

    // 1. O app `hello` numa tarefa própria (pilha de 256 KiB).
    let hello = apps::load("/sys/apps/hello")
        .and_then(|(m, w)| apps::spawn(m, w, sora_appvm::DEFAULT_FUEL))
        .ok()
        .and_then(|id| apps::wait(id, 1000));
    match hello {
        Some(f) if f.result.as_ref().is_ok_and(|r| r.status == Status::Ok) => {
            gate::pass("APP task");
            // C5d-2: o runtime rodou como processo de usuário.
            if f.ring == 3 {
                gate::pass("APP ring3");
            } else {
                gate::fail("APP ring3", "o runtime de apps não rodou em ring 3");
            }
        }
        other => {
            kprintln!("app hello: {other:?}");
            gate::fail("APP task", "o app não terminou com sucesso no processo");
            gate::fail("APP ring3", "sem resultado do runtime");
        }
    }

    // 2. Dois apps em loop infinito ao mesmo tempo. Sem preempção entre apps,
    //    o segundo só começaria depois que o primeiro terminasse; com ela, os
    //    intervalos de execução se sobrepõem.
    let Ok(spin) = crate::fs::vfs::read("/sys/conformance/a0/spin.wasm") else {
        gate::fail("APP concurrent", "spin.wasm ausente");
        return;
    };
    let manifest = |name: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []"
        ))
        .expect("manifesto de teste válido")
    };

    // Calibra o fuel para cada app durar ~20 ticks sozinho (a velocidade do
    // interpretador varia muito entre QEMU com e sem aceleração).
    const PROBE_FUEL: u64 = 2_000_000;
    let probe = apps::spawn(manifest("spin-probe"), spin.clone(), PROBE_FUEL)
        .ok()
        .and_then(|id| apps::wait(id, 3000));
    let Some(probe) = probe else {
        gate::fail("APP concurrent", "o app de calibração não terminou");
        return;
    };
    let per_tick = PROBE_FUEL / (probe.finished - probe.started).max(1);
    let fuel = (per_tick * 20).clamp(PROBE_FUEL, 2_000_000_000);

    let a = apps::spawn(manifest("spin-a"), spin.clone(), fuel);
    let b = apps::spawn(manifest("spin-b"), spin, fuel);
    let (Ok(a), Ok(b)) = (a, b) else {
        gate::fail("APP concurrent", "não foi possível iniciar os dois apps");
        return;
    };
    let (Some(fa), Some(fb)) = (apps::wait(a, 6000), apps::wait(b, 6000)) else {
        gate::fail("APP concurrent", "os apps não terminaram em 60 s");
        return;
    };
    let exhausted = |f: &apps::Finished| {
        f.result
            .as_ref()
            .is_ok_and(|r| r.status == Status::FuelExhausted)
    };
    let overlap = fa.started < fb.finished && fb.started < fa.finished;
    kprintln!(
        "apps: fuel {fuel} cada; {} ticks {}..{}, {} ticks {}..{}",
        fa.name,
        fa.started,
        fa.finished,
        fb.name,
        fb.started,
        fb.finished
    );
    if exhausted(&fa) && exhausted(&fb) && overlap {
        gate::pass("APP concurrent");
    } else {
        gate::fail("APP concurrent", "os apps não rodaram ao mesmo tempo");
    }
}

// --- C5d-1 --------------------------------------------------------------------

pub fn c5d() {
    use crate::process::{self, Exit, programs};

    // 1. Um processo em ring 3 faz syscalls (log, exit) e termina com código 42.
    let hello = process::spawn("ring3-hello", &programs::hello())
        .ok()
        .and_then(|id| process::wait(id, 500));
    match hello {
        Some(process::Finished {
            exit: Exit::Exited(42),
            logs,
            ..
        }) if logs.iter().any(|l| l == "Olá do Ring 3!") => {
            gate::pass("USER ring3");
        }
        other => {
            kprintln!("ring3-hello: {other:?}");
            gate::fail(
                "USER ring3",
                "o processo não registrou a mensagem ou não saiu com 42",
            );
        }
    }

    // 2. Falhas em ring 3 encerram só o processo.
    let faults = [
        ("ring3-pf", programs::fault_memory(), "#PF"),
        ("ring3-gp", programs::fault_privileged(), "#GP"),
    ];
    let mut ok = true;
    for (name, code, expected) in faults {
        let r = process::spawn(name, &code)
            .ok()
            .and_then(|id| process::wait(id, 500));
        let good = matches!(&r, Some(process::Finished { exit: Exit::Faulted(reason), .. }) if reason.starts_with(expected));
        kprintln!("{name}: {:?}", r.map(|f| f.exit));
        ok &= good;
    }
    if ok {
        gate::pass("USER fault");
    } else {
        gate::fail("USER fault", "falha em ring 3 não foi contida corretamente");
    }

    // 2b. W^X nos processos (C10d): só o código é executável; executar a
    //     pilha é #PF.
    let audit = process::wx_audit_user();
    let nx = process::spawn("ring3-nx", &programs::exec_stack())
        .ok()
        .and_then(|id| process::wait(id, 500));
    let nx_ok = matches!(&nx, Some(process::Finished { exit: Exit::Faulted(r), .. }) if r.starts_with("#PF"));
    kprintln!("user wx: {audit:?}; ring3-nx: {:?}", nx.map(|f| f.exit));
    if audit.is_ok_and(|a| a.wx == 0 && a.exec == 1) && nx_ok {
        gate::pass("USER wx");
    } else {
        gate::fail(
            "USER wx",
            "página de processo gravável e executável, ou a pilha executou",
        );
    }

    // 3. Um processo em laço infinito (sem syscalls) é preemptado: a kmain
    //    volta a rodar. Depois é morto e liberado.
    match process::spawn("ring3-spin", &programs::spin()) {
        Ok(id) => {
            let before = crate::sched::switches();
            crate::sched::sleep_ticks(10);
            let switched = crate::sched::switches() - before;
            let killed = process::kill(id);
            let result = process::wait(id, 500);
            if killed
                && switched > 0
                && matches!(
                    result,
                    Some(process::Finished {
                        exit: Exit::Killed,
                        ..
                    })
                )
            {
                gate::pass("USER preempt");
            } else {
                kprintln!("ring3-spin: killed={killed} trocas={switched} {result:?}");
                gate::fail(
                    "USER preempt",
                    "processo em ring 3 não foi preemptado/morto",
                );
            }
        }
        Err(e) => {
            kprintln!("ring3-spin: {e}");
            gate::fail("USER preempt", "não foi possível criar o processo");
        }
    }

    // 4. Todos os espaços de endereçamento foram liberados.
    let (frames, spaces) = (process::live_frames(), process::live_spaces());
    kprintln!("processos: {spaces} espaço(s) vivo(s), {frames} frame(s) em uso");
    if frames == 0 && spaces == 0 {
        gate::pass("USER cleanup");
    } else {
        gate::fail("USER cleanup", "memória de processo não foi liberada");
    }
}

// --- C5e ----------------------------------------------------------------------

pub fn c5e(prot: crate::arch::cpu::Protections) {
    use crate::arch::probe;
    use crate::mm::heap;
    use crate::process::{self, USER_CODE};

    // 1. Heap crescente: uma alocação maior que todo o heap já mapeado (o heap pode ter crescido
    //    antes, por exemplo ao carregar uma sysimg maior).
    let (before, _) = heap::stats();
    let size = (before.max(heap::HEAP_INITIAL as _) as usize) + 8 * 1024 * 1024;
    let mut big: Vec<u8> = Vec::new();
    let ok = big.try_reserve_exact(size).is_ok() && {
        big.resize(size, 0x5A);
        big[0] == 0x5A && big[size - 1] == 0x5A
    };
    drop(big);
    let (after, growths) = heap::stats();
    kprintln!(
        "heap: {} → {} MiB mapeados, {growths} crescimento(s)",
        before >> 20,
        after >> 20
    );
    if ok && after > before {
        gate::pass("MM heap grow");
    } else {
        gate::fail("MM heap grow", "o heap não cresceu para atender a alocação");
    }

    // 2. SMEP e SMAP ligados (o xtask usa `-cpu qemu64,+smep,+smap`).
    if prot.smep && prot.smap {
        gate::pass("CPU smep smap");
    } else {
        gate::fail(
            "CPU smep smap",
            "CPU sem SMEP/SMAP (QEMU sem -cpu ...,+smep,+smap?)",
        );
    }

    // 3. O kernel não consegue ler nem executar uma página de usuário, mas
    //    consegue ler dentro de `user_access` (o caminho das syscalls).
    let r = process::with_test_space(&[0xC3], || {
        let read = probe::read_blocked(USER_CODE);
        let exec = probe::exec_blocked(USER_CODE);
        let allowed = !crate::arch::cpu::user_access(|| probe::read_blocked(USER_CODE));
        (read, exec, allowed)
    });
    match r {
        Ok((true, true, true)) => gate::pass("CPU user isolation"),
        other => {
            kprintln!(
                "proteção: (leitura bloqueada, execução bloqueada, leitura com stac) = {other:?}"
            );
            gate::fail(
                "CPU user isolation",
                "o kernel acessou memória de usuário sem permissão",
            );
        }
    }
}

// --- C6 -----------------------------------------------------------------------

pub fn c6() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_host_common::gfx::{EventKind, InputEvent};

    use crate::fs::vfs;
    use crate::input::{Set1, hid_from_evdev};
    use crate::process::{self, Exit, programs};
    use crate::{apps, gui, input};

    // O compositor liga com a primeira janela (dentro de uma syscall, sem poder ler o disco):
    // a lista de apps do lançador é lida antes.
    gui::prepare();

    // 1. Tradução de teclas: PS/2 set 1 (com prefixo E0) e evdev → HID.
    let mut s = Set1::default();
    let seq = [0x1E, 0x9E, 0xE0, 0x48, 0x39, 0x5B];
    let got: Vec<_> = seq.iter().filter_map(|&b| s.feed(b)).collect();
    let want = [
        (EventKind::KeyDown, 0x04), // A
        (EventKind::KeyUp, 0x04),
        (EventKind::KeyDown, 0x52), // ↑
        (EventKind::KeyDown, 0x2C), // espaço
    ];
    let evdev = [hid_from_evdev(30), hid_from_evdev(28), hid_from_evdev(106)];
    if got == want && evdev == [Some(0x04), Some(0x28), Some(0x4F)] {
        gate::pass("INPUT translate");
    } else {
        kprintln!("input: set1 {got:?} evdev {evdev:?}");
        gate::fail("INPUT translate", "tradução de scancodes para HID errada");
    }

    // 2. Defesa em profundidade: o kernel recusa input sem a capability.
    let denied = process::spawn("ring3-nocap", &programs::input_poll_denied())
        .ok()
        .and_then(|id| process::wait(id, 200));
    match denied {
        Some(process::Finished {
            exit: Exit::Exited(-1),
            ..
        }) => gate::pass("SYS cap check"),
        other => {
            kprintln!("ring3-nocap: {other:?}");
            gate::fail("SYS cap check", "kernel entregou input sem a capability");
        }
    }

    // 3. Conformance A1 em ring 3, com o compositor de verdade por trás.
    let manifest = |caps: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"conf-a1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido")
    };
    let run = |file: &str, caps: &str, events: Vec<InputEvent>| {
        let wasm = vfs::read(&alloc::format!("/sys/conformance/a1/{file}")).ok()?;
        // Combustível folgado: swap/fence esperam o release assíncrono do compositor em laço.
        let job = apps::spawn_with_events(manifest(caps), wasm, 200_000_000, events).ok()?;
        apps::wait(job, 3000)
    };
    let key42 = InputEvent {
        kind: EventKind::KeyDown,
        surface: 1,
        code: 42,
        x: 0,
        y: 0,
    };
    let status = |f: &apps::Finished| f.result.as_ref().ok().map(|r| r.status.clone());
    let first_log = |f: &apps::Finished| {
        f.result
            .as_ref()
            .ok()
            .and_then(|r| r.logs.first().map(|(_, m)| m.clone()))
    };
    let mut ok = true;
    let mut check = |name: &str, passed: bool| {
        kprintln!(
            "conf a1: {name} → {}",
            if passed { "ok" } else { "DIVERGIU" }
        );
        ok &= passed;
    };

    let draw = run("draw.wasm", "\"log\", \"gfx\"", Vec::new());
    check(
        "draw",
        draw.as_ref().is_some_and(|f| {
            status(f) == Some(Status::Ok)
                && first_log(f).as_deref() == Some("desenhado")
                && f.ring == 3
                && f.frames.first().is_some_and(|fr| {
                    fr.width == 2
                        && fr.height == 2
                        && fr.presents == 1
                        && fr.pixels
                            == [
                                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255,
                            ]
                })
        }),
    );
    let mapped0 = gui::mapped_commits();
    let swap = run("swap.wasm", "\"log\", \"gfx\"", Vec::new());
    check(
        "swapchain",
        swap.as_ref().is_some_and(|f| {
            status(f) == Some(Status::Ok)
                && first_log(f).as_deref() == Some("swap")
                && f.frames
                    .first()
                    .is_some_and(|fr| fr.presents == 2 && fr.pixels[..4] == [0, 0, 255, 255])
        }),
    );
    let fence = run("fence.wasm", "\"log\", \"gfx\"", Vec::new());
    check(
        "fences",
        fence.as_ref().is_some_and(|f| {
            status(f) == Some(Status::Ok)
                && first_log(f).as_deref() == Some("fence")
                && f.frames.first().is_some_and(|fr| fr.presents == 2)
        }),
    );
    let nogfx = run("draw.wasm", "\"log\"", Vec::new());
    check(
        "draw sem gfx",
        nogfx
            .as_ref()
            .is_some_and(|f| status(f) == Some(Status::CapabilityDenied("gfx"))),
    );
    let bad = run("badpresent.wasm", "\"gfx\"", Vec::new());
    check(
        "badpresent",
        bad.as_ref().is_some_and(|f| {
            matches!(status(f), Some(Status::AppError(m)) if m.contains("present com 15 bytes"))
        }),
    );
    let key = run("input.wasm", "\"log\", \"input\"", alloc::vec![key42]);
    check(
        "input",
        key.as_ref().is_some_and(|f| {
            status(f) == Some(Status::Ok) && first_log(f).as_deref() == Some("tecla 42")
        }),
    );
    let empty = run("input.wasm", "\"log\", \"input\"", Vec::new());
    check(
        "input vazio",
        empty
            .as_ref()
            .is_some_and(|f| status(f) == Some(Status::AppError("sem evento".into()))),
    );
    if ok {
        gate::pass("CONF a1");
    } else {
        gate::fail(
            "CONF a1",
            "algum caso da conformance A1 divergiu da Linux Edition",
        );
    }

    // Os dois apps de swapchain escreveram direto na memória compartilhada (4 quadros).
    let mapped = gui::mapped_commits() - mapped0;
    kprintln!("swap mapeado: {mapped} quadro(s) sem cópia no kernel");
    if mapped >= 4 {
        gate::pass("SWAP mapped");
    } else {
        gate::fail("SWAP mapped", "os apps de swapchain não usaram buffers compartilhados com o compositor");
    }

    // 4. O compositor desenhou e o framebuffer confere com o que o app mandou.
    let (created, presents, verified, mismatches) = gui::stats();
    kprintln!(
        "gui: {created} janela(s), {presents} present(s), {verified} conferido(s), {mismatches} divergência(s)"
    );
    if created >= 1 && verified >= 1 && mismatches == 0 {
        gate::pass("GUI compositor");
    } else {
        gate::fail(
            "GUI compositor",
            "o framebuffer não mostra o quadro apresentado",
        );
    }

    // 5. O app gráfico de verdade (Rust + sora-sdk), o mesmo `.wasm` da Linux Edition.
    let gradient = apps::load("/sys/apps/gradient")
        .and_then(|(m, w)| apps::spawn(m, w, 500_000_000))
        .ok()
        .and_then(|job| apps::wait(job, 3000));
    let good = gradient.as_ref().is_some_and(|f| {
        status(f) == Some(Status::Ok)
            && f.frames
                .first()
                .is_some_and(|fr| fr.width == 320 && fr.height == 200 && fr.presents == 8)
    });
    if good {
        gate::pass("GUI gradient");
    } else {
        kprintln!(
            "gradient: {:?}",
            gradient.map(|f| (status(&f), f.frames.len()))
        );
        gate::fail(
            "GUI gradient",
            "o app gradient não apresentou 8 quadros 320x200",
        );
    }

    // 6. Daqui em diante, o teclado vai para a janela em foco.
    match input::init() {
        Ok(()) => gate::pass("INPUT inputd"),
        Err(e) => gate::fail("INPUT inputd", e),
    }
}

// --- A1c ----------------------------------------------------------------------

pub fn a1c(tsc_hz: u64, rtc: Option<u64>, source: crate::rng::Source) {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::fs::vfs;
    use crate::{apps, rng, time};

    // 1. Relógios: RTC plausível (depois de 2023) e monotônico avançando.
    let t0 = time::monotonic_ns();
    sched::sleep_ticks(2);
    let t1 = time::monotonic_ns();
    let (wall, _) = time::wall();
    kprintln!(
        "tempo: TSC {} MHz, resolução {} ns, RTC {rtc:?}, parede {wall}, Δ monotônico {} µs",
        tsc_hz / 1_000_000,
        time::resolution_ns(),
        (t1 - t0) / 1000
    );
    if wall > 1_700_000_000 && t1 > t0 + 5_000_000 {
        gate::pass("TIME clock");
    } else {
        gate::fail("TIME clock", "RTC inválido ou relógio monotônico parado");
    }

    // 2. Aleatório: duas saídas diferentes e não nulas.
    let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
    let filled = rng::fill(&mut a) && rng::fill(&mut b);
    kprintln!("rng: fonte {source:?}");
    if filled && a != b && a != [0; 32] {
        gate::pass("RNG seed");
    } else {
        gate::fail("RNG seed", "gerador aleatório não produz saídas distintas");
    }

    // 3. Conformance A1c em ring 3 (mesmas expectativas da Linux Edition).
    let manifest = |caps: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"conf-a1c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido")
    };
    let run = |file: &str, caps: &str| {
        let wasm = vfs::read(&alloc::format!("/sys/conformance/a1c/{file}")).ok()?;
        let job = apps::spawn(manifest(caps), wasm, 5_000_000).ok()?;
        let f = apps::wait(job, 1000)?;
        f.result.ok()
    };
    let logs = |r: &sora_appvm::Report| r.logs.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>();
    let cases: [(&str, bool); 4] = [
        (
            "wasi",
            run("wasi.wasm", "\"log\"").is_some_and(|r| {
                r.status == Status::Ok && logs(&r) == ["conf-a1c", "SORA_EDITION", "wasi ok"]
            }),
        ),
        (
            "exit",
            run("exit.wasm", "\"log\"")
                .is_some_and(|r| r.status == Status::Ok && logs(&r) == ["antes"]),
        ),
        (
            "exitcode",
            run("exitcode.wasm", "")
                .is_some_and(|r| r.status == Status::AppError("o app saiu com código 3".into())),
        ),
        (
            "pollable",
            run("pollable.wasm", "")
                .is_some_and(|r| matches!(&r.status, Status::Trap(m) if m.contains("pollables"))),
        ),
    ];
    let mut ok = true;
    for (name, passed) in cases {
        kprintln!(
            "conf a1c: {name} → {}",
            if passed { "ok" } else { "DIVERGIU" }
        );
        ok &= passed;
    }
    if ok {
        gate::pass("CONF a1c");
    } else {
        gate::fail(
            "CONF a1c",
            "algum caso da conformance A1c divergiu da Linux Edition",
        );
    }

    // 4. O app `sysinfo` de verdade (Rust + sora-sdk), o mesmo `.wasm` da Linux Edition.
    let sysinfo = apps::load("/sys/apps/sysinfo")
        .and_then(|(m, w)| apps::spawn(m, w, 100_000_000))
        .ok()
        .and_then(|job| apps::wait(job, 2000))
        .and_then(|f| f.result.ok());
    match sysinfo {
        Some(r) if r.status == Status::Ok && r.logs.len() == 5 => gate::pass("WASM sysinfo"),
        other => {
            kprintln!("sysinfo: {other:?}");
            gate::fail("WASM sysinfo", "o app sysinfo não rodou até o fim");
        }
    }
}

// --- A2a ----------------------------------------------------------------------

pub fn a2a() {
    use alloc::string::{String, ToString};

    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_host_common::fs::Fs;
    use sora_host_common::gfx::EventKind;

    use crate::fs::{home, vfs};
    use crate::input::{Set1, term_keys};
    use crate::{apps, gui};

    // 1. Teclas → caracteres do terminal (set 1 com shift).
    let mut set1 = Set1::default();
    let mut shift = false;
    let mut typed = Vec::new();
    for b in [0x2A, 0x1E, 0xAA, 0x1E, 0x0C, 0x1C] {
        if let Some((kind, hid)) = set1.feed(b) {
            if hid == sora_host_common::keys::LEFT_SHIFT {
                shift = kind == EventKind::KeyDown;
            } else if kind == EventKind::KeyDown {
                typed.extend(term_keys(hid, shift, false, false).into_iter().flatten());
            }
        }
    }
    use sora_host_common::keys::{Key, KeyCode};
    let want = [
        Key::char('A'),
        Key::char('a'),
        Key::char('-'),
        Key::special(KeyCode::Enter),
    ];
    if typed == want {
        gate::pass("TERM keys");
    } else {
        kprintln!("term keys: {typed:?}");
        gate::fail("TERM keys", "teclas não viraram os caracteres esperados");
    }

    // 2. Pasta pessoal no FAT32 (/data/home) com as regras da ABI.
    let mut fs = home::HomeFs;
    // Restos de uma execução interrompida.
    for leftover in ["conf/a.txt", "conf", "docs/nota.txt", "docs", "selftst.txt"] {
        let _ = fs.remove(leftover);
    }
    let home_ok = home::ensure().is_ok()
        && fs.write("selftst.txt", b"oi").is_ok()
        && fs.read("selftst.txt").as_deref() == Ok(&b"oi"[..])
        && fs
            .list("")
            .is_ok_and(|l| l.iter().any(|e| e.name == "selftst.txt" && e.size == 2))
        && fs
            .read("Ruim?TXT")
            .is_err_and(|e| e.to_string() == "caminho inválido: Ruim?TXT")
        && fs.remove("selftst.txt").is_ok()
        && vfs::exists("/data/home/selftst.txt") == Ok(false);
    if home_ok {
        gate::pass("FS home");
    } else {
        gate::fail(
            "FS home",
            "pasta pessoal /data/home não se comporta como a ABI pede",
        );
    }

    // 3. Conformance A2a em ring 3 (mesmas expectativas da Linux Edition).
    let manifest = |caps: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"conf-a2a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido")
    };
    let run = |file: &str, caps: &str, lines: Vec<&str>| {
        let wasm = vfs::read(&alloc::format!("/sys/conformance/a2a/{file}")).ok()?;
        let opts = apps::Opts {
            term_input: Some(lines.into_iter().map(String::from).collect()),
            ..apps::Opts::default()
        };
        let job = apps::spawn_opts(manifest(caps), wasm, 20_000_000, opts).ok()?;
        apps::wait(job, 3000)
    };
    let status = |f: &apps::Finished| f.result.as_ref().ok().map(|r| r.status.clone());
    let logs = |f: &apps::Finished| {
        f.result
            .as_ref()
            .map(|r| r.logs.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let cases = [
        (
            "term",
            run("term.wasm", "\"term\"", alloc::vec!["abc", "de"]).is_some_and(|f| {
                status(&f) == Some(Status::Ok) && f.term_output == "ola\nabc\nde\nfim\n"
            }),
        ),
        (
            "term sem entrada",
            run("term.wasm", "\"term\"", Vec::new()).is_some_and(|f| f.term_output == "ola\nfim\n"),
        ),
        (
            "fs",
            run("fs.wasm", "\"log\", \"fs\"", Vec::new()).is_some_and(|f| {
                status(&f) == Some(Status::Ok)
                    && logs(&f)
                        == [
                            "a.txt",
                            "não existe: nao.txt",
                            "caminho inválido: Grande?TXT",
                            "pasta não está vazia: conf",
                            "fs ok",
                        ]
            }),
        ),
        (
            "fs sem capability",
            run("fs.wasm", "\"log\"", Vec::new())
                .is_some_and(|f| status(&f) == Some(Status::CapabilityDenied("fs"))),
        ),
    ];
    let mut ok = true;
    for (name, passed) in cases {
        kprintln!(
            "conf a2a: {name} → {}",
            if passed { "ok" } else { "DIVERGIU" }
        );
        ok &= passed;
    }
    if ok {
        gate::pass("CONF a2a");
    } else {
        gate::fail(
            "CONF a2a",
            "algum caso da conformance A2a divergiu da Linux Edition",
        );
    }

    // 4. O terminal desenhou texto e o framebuffer confere.
    let (writes, ink) = gui::term_stats();
    let (_, _, _, mismatches) = gui::stats();
    kprintln!(
        "terminal: {writes} escrita(s), {ink} pixel(s) de texto, {mismatches} divergência(s)"
    );
    if writes > 0 && ink > 0 && mismatches == 0 {
        gate::pass("GUI terminal");
    } else {
        gate::fail("GUI terminal", "a janela de terminal não mostrou o texto");
    }

    // 5. Utilitários de verdade (Rust + sora-sdk), em sequência, na pasta pessoal.
    let util = |name: &str, args: &[&str]| {
        let (m, w) = apps::load(&alloc::format!("/sys/apps/{name}")).ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 200_000_000, opts).ok()?, 3000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let ok_out = |r: Option<(Status, String)>| r.filter(|(s, _)| *s == Status::Ok).map(|(_, o)| o);
    let steps: [(&str, bool); 8] = [
        (
            "echo",
            ok_out(util("echo", &["ola", "mundo"])).as_deref() == Some("ola mundo\n"),
        ),
        ("mkdir", ok_out(util("mkdir", &["docs"])).is_some()),
        (
            "put",
            ok_out(util("put", &["docs/nota.txt", "ola", "mundo"])).is_some(),
        ),
        (
            "cat",
            ok_out(util("cat", &["docs/nota.txt"])).as_deref() == Some("ola mundo\n"),
        ),
        (
            "ls",
            ok_out(util("ls", &["docs"]))
                .is_some_and(|o| o.starts_with("nota.txt") && o.trim_end().ends_with("10")),
        ),
        (
            "hexdump",
            ok_out(util("hexdump", &["docs/nota.txt"]))
                .is_some_and(|o| o.starts_with("00000000  6f 6c 61 20")),
        ),
        (
            "rm",
            ok_out(util("rm", &["docs/nota.txt", "docs"])).is_some(),
        ),
        (
            "cat inexistente",
            util("cat", &["docs/nota.txt"]).is_some_and(|(s, o)| {
                s == Status::AppError("o app saiu com código 1".into())
                    && o == "cat: não existe: docs\n"
            }),
        ),
    ];
    let mut ok = true;
    for (name, passed) in steps {
        kprintln!("util: {name} → {}", if passed { "ok" } else { "FALHOU" });
        ok &= passed;
    }
    if ok {
        gate::pass("UTIL coreutils");
    } else {
        gate::fail("UTIL coreutils", "algum utilitário não fez o esperado");
    }
}

// --- A2b ----------------------------------------------------------------------

pub fn a2b() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    // 1. Conformance A2b: o pai inicia `child` (/sys/apps/child) no mesmo terminal.
    let manifest = |caps: &str| {
        Manifest::parse(&alloc::format!(
            "name = \"conf-a2b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido")
    };
    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/a2b/parent.wasm").ok()?;
        let opts = apps::Opts {
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        apps::wait(
            apps::spawn_opts(manifest(caps), wasm, 20_000_000, opts).ok()?,
            3000,
        )
    };
    let full = run("\"log\", \"term\", \"proc\"");
    let full_ok = full.as_ref().is_some_and(|f| {
        f.term_output == "oi\nfim\n"
            && f.result.as_ref().is_ok_and(|r| {
                r.status == Status::Ok
                    && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>()
                        == [
                            "o app saiu com código 3",
                            "app não encontrado: nada",
                            "achou child",
                        ]
            })
    });
    let denied = run("\"log\", \"term\"").is_some_and(|f| {
        f.result
            .as_ref()
            .is_ok_and(|r| r.status == Status::CapabilityDenied("proc"))
    });
    kprintln!(
        "conf a2b: proc → {}, sem capability → {}",
        if full_ok { "ok" } else { "DIVERGIU" },
        if denied { "ok" } else { "DIVERGIU" }
    );
    if !full_ok {
        kprintln!(
            "conf a2b: {:?}",
            full.map(|f| (f.term_output, f.result.map(|r| (r.status, r.logs))))
        );
    }
    if full_ok && denied {
        gate::pass("CONF a2b");
    } else {
        gate::fail("CONF a2b", "a conformance A2b divergiu da Linux Edition");
    }

    // 2. O shell de verdade com uma sessão roteirizada (apps reais por baixo).
    let script = [
        "echo oi",
        "put shtest.txt abc",
        "cat shtest.txt",
        "rm shtest.txt",
        "nada",
        "sair",
    ];
    let session = apps::load("/sys/apps/shell").ok().and_then(|(m, w)| {
        let opts = apps::Opts {
            term_input: Some(script.iter().map(|s| String::from(*s)).collect()),
            ..apps::Opts::default()
        };
        apps::wait(apps::spawn_opts(m, w, 2_000_000_000, opts).ok()?, 6000)
    });
    let out = session
        .as_ref()
        .map(|f| f.term_output.as_str())
        .unwrap_or("");
    let good = session
        .as_ref()
        .is_some_and(|f| f.result.as_ref().is_ok_and(|r| r.status == Status::Ok))
        && out.contains("sora> oi\n")
        && out.contains("sora> abc\n")
        && out.contains("nada: app não encontrado: nada\n");
    if good {
        gate::pass("SHELL script");
    } else {
        kprintln!("shell: {out:?}");
        gate::fail(
            "SHELL script",
            "a sessão roteirizada do shell não saiu como esperado",
        );
    }
}

// --- A2c ----------------------------------------------------------------------

pub fn a2c() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_host_common::fs::Fs;
    use sora_host_common::keys::parse_script;

    use crate::apps;
    use crate::fs::{home, vfs};
    use crate::gui::Grid;

    // 1. Subconjunto ANSI na grade do terminal.
    let mut g = Grid::new();
    g.write("ola\nmundo\x1b[2J\x1b[3;5Hxy\x1b[7mz\x1b[0m!\x1b[3;6H\x1b[K\x1b[2;1Hab\x1b[?25l");
    let ansi_ok = g.char_at(0, 0) == ' '
        && g.char_at(0, 1) == 'a'
        && g.char_at(1, 1) == 'b'
        && g.char_at(4, 2) == 'x'
        && g.char_at(5, 2) == ' '
        && g.char_at(6, 2) == ' '
        && g.cursor() == (2, 1);
    let mut inv = Grid::new();
    inv.write("\x1b[7mz\x1b[0m!");
    if ansi_ok && inv.inverse_at(0, 0) && !inv.inverse_at(1, 0) {
        gate::pass("TERM ansi");
    } else {
        gate::fail(
            "TERM ansi",
            "a grade do terminal não interpretou o ANSI da ABI",
        );
    }

    // 2. Conformance A2c: teclas cruas roteirizadas + ANSI passando direto.
    let keys_run = |script: &str| {
        let wasm = vfs::read("/sys/conformance/a2c/keys.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-a2c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]",
        )
        .ok()?;
        let opts = apps::Opts {
            term_keys: parse_script(script),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, wasm, 5_000_000, opts).ok()?, 3000)?;
        f.result.as_ref().ok().filter(|r| r.status == Status::Ok)?;
        Some(f.term_output)
    };
    let a = keys_run("aB<enter><up><ctrl-s><esc>");
    let b = keys_run("");
    let conf_ok =
        a.as_deref() == Some("\x1b[2J\x1b[HaBEu^sX") && b.as_deref() == Some("\x1b[2J\x1b[H");
    kprintln!(
        "conf a2c: teclas → {}",
        if conf_ok { "ok" } else { "DIVERGIU" }
    );
    if conf_ok {
        gate::pass("CONF a2c");
    } else {
        kprintln!("conf a2c: {a:?} / {b:?}");
        gate::fail("CONF a2c", "a conformance A2c divergiu da Linux Edition");
    }

    // 3. O editor de verdade, com teclas roteirizadas, na pasta pessoal.
    let mut fs = home::HomeFs;
    let _ = fs.remove("edtest.txt");
    let edit = |script: &str| {
        let (m, w) = apps::load("/sys/apps/edit").ok()?;
        let opts = apps::Opts {
            args: alloc::vec![String::from("edtest.txt")],
            term_keys: parse_script(script),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 500_000_000, opts).ok()?, 6000)?;
        f.result.ok().map(|r| r.status)
    };
    let first = edit("ola<enter>mundo<ctrl-s><ctrl-q>");
    let after_first = fs.read("edtest.txt");
    // Ctrl+Q com alteração pede confirmação; depois salva e sai.
    let second = edit("<down><end>!<ctrl-q><ctrl-s><ctrl-q>");
    let after_second = fs.read("edtest.txt");
    let _ = fs.remove("edtest.txt");
    let edit_ok = first == Some(Status::Ok)
        && second == Some(Status::Ok)
        && after_first.as_deref() == Ok(&b"ola\nmundo\n"[..])
        && after_second.as_deref() == Ok(&b"ola\nmundo!\n"[..]);
    if edit_ok {
        gate::pass("EDIT script");
    } else {
        kprintln!("edit: {first:?} {after_first:?} / {second:?} {after_second:?}");
        gate::fail("EDIT script", "o editor não gravou o texto esperado");
    }
}

// --- A3a ----------------------------------------------------------------------

pub fn a3a() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_parts::{Table, read_table};

    use crate::fs::vfs;
    use crate::{apps, storage};

    // 1. O kernel lê a GPT do disco de conformance com o mesmo crate dos apps.
    let disks = storage::disks();
    kprintln!(
        "discos: {}",
        disks
            .iter()
            .map(|d| alloc::format!("{}={}({})", d.id, d.name, d.sectors))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let conf = disks.iter().find(|d| d.name == "conf");
    let table = conf.map(|d| read_table(d.sectors, |lba, n| storage::read(d.id, lba, n)));
    let parts_ok = matches!(&table, Some(Ok(Table::Gpt { partitions, .. }))
        if partitions.len() == 2
            && partitions[0].name == "SORA-EFI"
            && partitions[0].type_name() == "EFI System"
            && partitions[1].name == "SORA-DADOS"
            && partitions[1].last_lba == 8158);
    if parts_ok {
        gate::pass("PARTS gpt");
    } else {
        kprintln!("parts: {table:?}");
        gate::fail(
            "PARTS gpt",
            "GPT do disco de conformance não foi lida como esperado",
        );
    }

    // 2. Conformance A3a em ring 3.
    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/a3a/storage.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-a3a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?
            .result
            .ok()
    };
    let full = run("\"log\", \"storage\"");
    let full_ok = full.as_ref().is_some_and(|r| {
        r.status == Status::Ok
            && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>()
                == [
                    "achou conf",
                    "fora do disco: lba 8192",
                    "disco não existe: 99",
                    "quantidade inválida: 0",
                    "gpt ok",
                ]
    });
    let denied = run("\"log\"").is_some_and(|r| r.status == Status::CapabilityDenied("storage"));
    if full_ok && denied {
        gate::pass("CONF a3a");
    } else {
        kprintln!("conf a3a: {full:?} / sem capability ok? {denied}");
        gate::fail("CONF a3a", "a conformance A3a divergiu da Linux Edition");
    }

    // 3. O app `disks` (Rust + sora-parts em WASM).
    let out = apps::load("/sys/apps/disks").ok().and_then(|(m, w)| {
        let opts = apps::Opts {
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 500_000_000, opts).ok()?, 6000)?;
        f.result.ok().filter(|r| r.status == Status::Ok)?;
        Some(f.term_output)
    });
    let out: String = out.unwrap_or_default();
    if out.contains("conf")
        && out.contains("GPT")
        && out.contains("SORA-EFI")
        && out.contains("SORA-DADOS")
    {
        gate::pass("DISKS app");
    } else {
        kprintln!("disks: {out:?}");
        gate::fail("DISKS app", "o app disks não listou o disco de conformance");
    }

    i5c();
}

/// I5c: `storage.write`. Trava do kernel (discos protegidos e `read-only` em `disks`) e a
/// conformance `i5c` em ring 3 (mesmos logs da Linux Edition).
fn i5c() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::fs::vfs;
    use crate::{apps, storage};

    // Trava: só `scratch` aceita escrita; `sys`, `data` e os discos de teste não.
    let disks = storage::disks();
    let by = |n: &str| disks.iter().find(|d| d.name == n);
    let scratch = by("scratch");
    let writable_ok = scratch.is_some_and(|d| !d.read_only);
    let protected: Vec<&str> = ["sys", "data", "conf", "resc"]
        .into_iter()
        .filter(|n| by(n).is_some_and(|d| !d.read_only))
        .collect();
    let sector = [0x5Au8; 512];
    let refused = ["sys", "data", "conf", "resc"].iter().all(|n| {
        by(n).is_none_or(|d| storage::write(d.id, 8, &sector) == Err(sora_host_common::storage::PROTECTED.into()))
    });
    let bad_size = scratch.is_some_and(|d| storage::write(d.id, 8, &sector[..100]).is_err());
    let past_end = scratch.is_some_and(|d| storage::write(d.id, d.sectors, &sector).is_err());
    let ok = scratch.is_some_and(|d| {
        storage::write(d.id, 12, &sector).is_ok()
            && storage::read(d.id, 12, 1).is_ok_and(|b| b == sector)
    });
    if writable_ok && protected.is_empty() && refused && bad_size && past_end && ok {
        gate::pass("DISK guard");
    } else {
        kprintln!(
            "disk guard: scratch gravável={writable_ok} desprotegidos={protected:?} recusa={refused} tamanho={bad_size} fim={past_end} gravou={ok}"
        );
        gate::fail("DISK guard", "a trava de escrita em disco não se comportou como esperado");
    }

    // Conformance em ring 3.
    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/i5c/disk-write.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-i5c\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?
            .result
            .ok()
    };
    let full = run("\"log\", \"storage\", \"disk-write\"");
    let full_ok = full.as_ref().is_some_and(|r| {
        r.status == Status::Ok
            && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>()
                == [
                    "gravou e leu igual",
                    "tamanho inválido: 100",
                    "fora do disco: lba 2048",
                    "disco protegido contra escrita",
                ]
    });
    let denied =
        run("\"log\", \"storage\"").is_some_and(|r| r.status == Status::CapabilityDenied("disk-write"));
    if full_ok && denied {
        gate::pass("CONF i5c");
    } else {
        kprintln!("conf i5c: {full:?} / sem capability ok? {denied}");
        gate::fail("CONF i5c", "a conformance I5c divergiu da Linux Edition");
    }

    i5d();
}

/// I5d: escrita em NVMe e SATA (disco em branco do QEMU de cada barramento) e a trava por
/// layout SORAOS.
fn i5d() {
    use sora_parts::{EFI_SYSTEM, Guid, NewPartition, gpt_blocks};

    use crate::storage;

    // 200 setores (vários blocos de 64) com um padrão que muda a cada setor, no meio do disco,
    // e um setor no último LBA; lê tudo de volta.
    let roundtrip = |id: u32, sectors: u64| -> bool {
        let big: Vec<u8> = (0..200 * 512usize).map(|i| (i / 512 + i % 251) as u8).collect();
        let last = [0xC3u8; 512];
        storage::write(id, 100, &big).is_ok()
            && storage::write(id, sectors - 1, &last).is_ok()
            && storage::read(id, 100, 200).is_ok_and(|b| b == big)
            && storage::read(id, sectors - 1, 1).is_ok_and(|b| b == last)
    };
    let disks = storage::disks();
    let pick = |prefix: &str| disks.iter().find(|d| d.name.starts_with(prefix));

    let nv = pick("nv");
    let nv_ok = nv.is_some_and(|d| !d.read_only && roundtrip(d.id, d.sectors));
    if nv_ok {
        gate::pass("DISK nvme write");
    } else {
        kprintln!("disk nvme: {:?}", nv);
        gate::fail("DISK nvme write", "escrita em NVMe não gravou/leu de volta");
    }
    let sd = pick("sd");
    let sd_ok = sd.is_some_and(|d| !d.read_only && roundtrip(d.id, d.sectors));
    if sd_ok {
        gate::pass("DISK sata write");
    } else {
        kprintln!("disk sata: {:?}", sd);
        gate::fail("DISK sata write", "escrita em SATA não gravou/leu de volta");
    }

    // Layout: o disco de conformance já tem partições `SORA-*` (protegido de qualquer forma);
    // o NVMe em branco passa a ter depois que a GPT é gravada, e continua gravável porque foi
    // reivindicado por este boot. Um disco SATA de resgate (sem layout) não é gravável.
    let idx = |d: &sora_host_common::storage::DiskInfo| d.id as usize;
    let conf_layout = disks.iter().find(|d| d.name == "conf").is_some_and(|d| storage::has_sora_layout(idx(d)));
    let resc = disks.iter().find(|d| d.name == "resc");
    let resc_plain = resc.is_some_and(|d| d.read_only && !storage::has_sora_layout(idx(d)));
    let layout_ok = nv.is_some_and(|d| {
        let before = storage::has_sora_layout(idx(d));
        let g = gpt_blocks(
            d.sectors,
            Guid::parse("50524153-4F43-4E4F-4600-0000000000A1"),
            &[NewPartition { kind: EFI_SYSTEM, first_lba: 2048, last_lba: 4095, name: "SORA-ESP" }],
        );
        let wrote = storage::write(d.id, 0, &g.mbr).is_ok()
            && storage::write(d.id, 1, &g.primary).is_ok()
            && storage::write(d.id, g.backup_lba, &g.backup).is_ok();
        let after = storage::has_sora_layout(idx(d));
        let still_writable = storage::writable(idx(d));
        !before && wrote && after && still_writable
    });
    if conf_layout && resc_plain && layout_ok {
        gate::pass("DISK layout");
    } else {
        kprintln!("disk layout: conf={conf_layout} resc={resc_plain} nvme={layout_ok}");
        gate::fail("DISK layout", "a trava por layout SORAOS não se comportou como esperado");
    }

    // I5e: o kernel acha o volume A/B dentro da GPT (partição `SORABOOT`, tipo e nome certos).
    sysimg_gpt(nv);
    data_gpt(nv);
}

/// I5e: com a GPT do instalador num disco NVMe, `sysimg::locate_gpt_volume` acha o bloco de
/// controle e os slots (setores absolutos); tipo de partição errado ou o disco A/B dos gates à
/// frente não enganam.
fn sysimg_gpt(nv: Option<&sora_host_common::storage::DiskInfo>) {
    use sora_parts::layout::{Role, SORA_DATA};
    use sora_parts::{Guid, NewPartition, gpt_blocks};
    use sora_sysimg::boot::Control;

    use crate::fs::sysimg::{self, Volume};
    use crate::storage;

    let ok = nv.is_some_and(|d| {
        let idx = d.id as usize;
        let disk = Guid::parse("50524153-4F43-4E4F-4600-0000000000A2");
        let part = |role: Role, first: u64, last: u64| NewPartition {
            kind: role.kind(),
            first_lba: first,
            last_lba: last,
            name: role.name(),
        };
        let write_gpt = |parts: &[NewPartition]| {
            let g = gpt_blocks(d.sectors, disk, parts);
            storage::write(d.id, 0, &g.mbr).is_ok()
                && storage::write(d.id, 1, &g.primary).is_ok()
                && storage::write(d.id, g.backup_lba, &g.backup).is_ok()
        };
        let layout = [
            part(Role::Esp, 2048, 3071),
            part(Role::Control, 4096, 4097),
            part(Role::SlotA, 4608, 5631),
            part(Role::SlotB, 5632, 6655),
        ];
        let c = Control::with_slots((4608, 1024), (5632, 1024), 1);
        let wrote = write_gpt(&layout) && storage::write(d.id, 4096, &c.encode()).is_ok();
        let vol = Volume { disk: idx, control: 4096 };
        let found = sysimg::locate_gpt_volume(idx) == Some(vol);
        let readback = sysimg::read_control(vol) == Ok(c);
        // Sem bloco de controle na partição: não é um volume A/B.
        let empty = storage::write(d.id, 4096, &[0u8; 512]).is_ok()
            && sysimg::locate_gpt_volume(idx).is_none();
        // `SORABOOT` com o GUID de tipo de outra coisa: também não.
        let mut forged = layout;
        forged[1].kind = SORA_DATA;
        let forged_none = storage::write(d.id, 4096, &c.encode()).is_ok()
            && write_gpt(&forged)
            && sysimg::locate_gpt_volume(idx).is_none();
        // O disco A/B dos gates continua à frente (o instalado só vale sem ramdisk).
        let legacy = sysimg::ab_volume().is_some_and(|v| v.disk != idx && v.control == 0);
        wrote && found && readback && empty && forged_none && legacy
    });
    if ok {
        gate::pass("SYSIMG gpt");
    } else {
        kprintln!("sysimg gpt: nvme {nv:?}");
        gate::fail("SYSIMG gpt", "o kernel não achou o volume A/B dentro da GPT");
    }
}

/// I5f: a partição `SORA-DATA` de um disco instalado vira um sora-fs (`VibeDisk::Part`): acha a
/// partição pela GPT, formata, grava um arquivo, remonta e relê.
fn data_gpt(nv: Option<&sora_host_common::storage::DiskInfo>) {
    use sora_parts::layout::Role;
    use sora_parts::{Guid, NewPartition, gpt_blocks};

    use crate::fs::vfs::VibeDisk;
    use crate::storage;

    let ok = nv.is_some_and(|d| {
        let idx = d.id as usize;
        let g = gpt_blocks(
            d.sectors,
            Guid::parse("50524153-4F43-4E4F-4600-0000000000A3"),
            &[NewPartition { kind: Role::Data.kind(), first_lba: 2048, last_lba: 8000, name: Role::Data.name() }],
        );
        let wrote = storage::write(d.id, 0, &g.mbr).is_ok()
            && storage::write(d.id, 1, &g.primary).is_ok()
            && storage::write(d.id, g.backup_lba, &g.backup).is_ok();
        let Some(p) = storage::partition(idx, Role::Data) else {
            return false;
        };
        let part = || VibeDisk::Part { disk: idx, first: p.first_lba, sectors: p.sectors() };
        let fmt = sora_fs::FormatOptions { blocks: None, uuid: 0x1F5D, time: 0 };
        let formatted = sora_fs::format(&part(), &fmt).is_ok();
        let wrote_file = sora_fs::Fs::mount(part(), sora_fs::MountOptions::default())
            .and_then(|mut fs| {
                fs.mkdir_all("/etc")?;
                fs.write_file("/etc/locale.conf", b"LANG=pt_BR.UTF-8\n")?;
                fs.sync()
            })
            .is_ok();
        // Remonta do zero e relê; o sora-fs só fica de pé se `probe` reconhece a partição.
        let probed = matches!(sora_fs::probe(&part()), Ok(sora_fs::Probe::VibeFs));
        let read_back = sora_fs::Fs::mount(part(), sora_fs::MountOptions::default())
            .and_then(|mut fs| fs.read_file("/etc/locale.conf"))
            .is_ok_and(|b| b == b"LANG=pt_BR.UTF-8\n");
        // Fora da partição o `VibeDisk::Part` não deixa passar.
        let mut one = [0u8; 4096];
        let fenced = sora_fs::BlockDevice::read_blocks(&part(), p.sectors(), &mut one).is_err();
        wrote && p.first_lba == 2048 && formatted && wrote_file && probed && read_back && fenced
    });
    if ok {
        gate::pass("DATA gpt");
    } else {
        kprintln!("data gpt: nvme {nv:?}");
        gate::fail("DATA gpt", "o sora-fs não funcionou dentro da partição SORA-DATA");
    }
}

// --- A3b ----------------------------------------------------------------------

/// Partição como dispositivo de blocos somente leitura (para o gate `FAT32 lfn`).
struct PartDev {
    disk: u32,
    start: u64,
    sectors: u64,
}

impl sora_ntfs::SectorReader for PartDev {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ntfs::IoError> {
        sora_fat32::BlockDevice::read(self, lba, buf).map_err(|_| sora_ntfs::IoError)
    }
}

impl sora_ext4::SectorReader for PartDev {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ext4::IoError> {
        sora_fat32::BlockDevice::read(self, lba, buf).map_err(|_| sora_ext4::IoError)
    }
}

impl sora_fat32::BlockDevice for PartDev {
    /// Em pedaços de até 256 setores (o limite de `storage::read`).
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_fat32::IoError> {
        let total = (buf.len() / 512) as u64;
        if lba + total > self.sectors {
            return Err(sora_fat32::IoError);
        }
        let mut done = 0u64;
        while done < total {
            let n = (total - done).min(256);
            let data = crate::storage::read(self.disk, self.start + lba + done, n as u32)
                .map_err(|_| sora_fat32::IoError)?;
            let a = done as usize * 512;
            buf[a..a + data.len()].copy_from_slice(&data);
            done += n;
        }
        Ok(())
    }
    fn write(&mut self, _: u64, _: &[u8]) -> Result<(), sora_fat32::IoError> {
        Err(sora_fat32::IoError)
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }
}

pub fn a3b() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_fat32::testimg;
    use sora_host_common::fs::Fs;

    use crate::fs::home;
    use crate::{apps, storage};

    // 1. O kernel monta a partição FAT32 do disco `resc` (somente leitura) e lê
    //    nomes longos.
    let resc = storage::disks().into_iter().find(|d| d.name == "resc");
    let fat_ok = resc.as_ref().is_some_and(|d| {
        let dev = PartDev {
            disk: d.id,
            start: testimg::PART_START,
            sectors: d.sectors - testimg::PART_START,
        };
        let Ok(mut fs) = sora_fat32::Fat32::mount(dev) else {
            return false;
        };
        let root = fs.list("/").unwrap_or_default();
        fs.label() == testimg::LABEL
            && root
                .iter()
                .any(|e| e.long_name.as_deref() == Some("Leia-me primeiro.txt"))
            && fs.read_file("/Documentos Importantes/nota.txt").as_deref()
                == Ok(&b"ola do disco\n"[..])
            && fs.read_file("/docs/grande.bin") == Ok(testimg::big_file())
    });
    if fat_ok {
        gate::pass("FAT32 lfn");
    } else {
        gate::fail(
            "FAT32 lfn",
            "partição FAT32 do disco resc não foi lida como esperado",
        );
    }

    // 2. O app `rescue` (sora-parts + sora-fat32 em WASM, só lendo o disco).
    let rescue = |args: &[&str]| {
        let (m, w) = apps::load("/sys/apps/rescue").ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 2_000_000_000, opts).ok()?, 9000)?;
        Some((f.result.ok()?.status, f.term_output))
    };
    let mut home_fs = home::HomeFs;
    let _ = home_fs.remove("grande.bin");
    let mut ok = true;
    let mut step = |name: &str, run: &mut dyn FnMut() -> bool| {
        let t0 = crate::arch::apic::ticks();
        let passed = run();
        let ms = (crate::arch::apic::ticks() - t0) * (1000 / crate::arch::apic::HZ);
        kprintln!(
            "rescue: {name} → {} ({ms} ms)",
            if passed { "ok" } else { "FALHOU" }
        );
        ok &= passed;
    };
    step("ls", &mut || {
        rescue(&["ls", "resc", "1"]).is_some_and(|(s, o)| {
            s == Status::Ok
                && o.contains("Leia-me primeiro.txt")
                && o.contains("Documentos Importantes/")
        })
    });
    step("cat", &mut || {
        rescue(&["cat", "resc", "1", "Documentos Importantes/nota.txt"])
            .is_some_and(|(s, o)| s == Status::Ok && o == "ola do disco\n")
    });
    step("cp", &mut || {
        rescue(&["cp", "resc", "1", "/docs/grande.bin", "grande.bin"])
            .is_some_and(|(s, _)| s == Status::Ok)
            && home_fs.read("grande.bin") == Ok(testimg::big_file())
    });
    step("não existe", &mut || {
        rescue(&["cat", "resc", "1", "/nada.txt"]).is_some_and(|(s, o)| {
            s == Status::AppError("o app saiu com código 1".into())
                && o == "rescue: /nada.txt: não existe\n"
        })
    });
    step("fs desconhecido", &mut || {
        rescue(&["ls", "conf", "2"])
            .is_some_and(|(_, o)| o == "rescue: sistema de arquivos desconhecido\n")
    });
    let _ = home_fs.remove("grande.bin");
    if ok {
        gate::pass("RESCUE fat32");
    } else {
        gate::fail("RESCUE fat32", "o app rescue não leu/copiou como esperado");
    }
}

// --- A3c ----------------------------------------------------------------------

pub fn a3c() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_ext4::{Ext4, Kind};
    use sora_host_common::fs::Fs;
    use sora_parts::{Table, read_table};

    use crate::fs::home;
    use crate::{apps, storage};

    let big = || (0..300_000).map(|i| (i % 251) as u8).collect::<Vec<u8>>();

    // 1. O kernel lê a partição 2 (ext4) do disco `resc` com o mesmo crate do app.
    let resc = storage::disks().into_iter().find(|d| d.name == "resc");
    let part = resc.as_ref().and_then(|d| {
        match read_table(d.sectors, |lba, n| storage::read(d.id, lba, n)) {
            Ok(Table::Mbr(p)) => p.into_iter().find(|p| p.index == 2).map(|p| (d.id, p)),
            _ => None,
        }
    });
    let ext_ok = part.is_some_and(|(disk, p)| {
        let dev = PartDev {
            disk,
            start: p.first_lba,
            sectors: p.sectors(),
        };
        let Ok(mut fs) = Ext4::mount(dev) else {
            return false;
        };
        fs.label() == "SORAEXT4"
            && fs.list("/muitos").is_ok_and(|l| l.len() == 300)
            && fs.read_file("/dados/grande.bin", 1 << 20) == Ok(big())
            && fs.read_link("/link").as_deref() == Ok("leiame.txt")
            && fs.list("/").is_ok_and(|l| {
                l.iter()
                    .any(|e| e.name == "Documentos Importantes" && e.kind == Kind::Dir)
            })
    });
    if ext_ok {
        gate::pass("EXT4 read");
    } else {
        gate::fail(
            "EXT4 read",
            "partição ext4 do disco resc não foi lida como esperado",
        );
    }

    // 2. O app `rescue` com a partição ext4.
    let rescue = |args: &[&str]| {
        let (m, w) = apps::load("/sys/apps/rescue").ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 4_000_000_000, opts).ok()?, 12000)?;
        Some((f.result.ok()?.status, f.term_output))
    };
    let mut home_fs = home::HomeFs;
    let _ = home_fs.remove("grande4.bin");
    let mut ok = true;
    let mut step = |name: &str, run: &mut dyn FnMut() -> bool| {
        let t0 = crate::arch::apic::ticks();
        let passed = run();
        let ms = (crate::arch::apic::ticks() - t0) * (1000 / crate::arch::apic::HZ);
        kprintln!(
            "rescue ext4: {name} → {} ({ms} ms)",
            if passed { "ok" } else { "FALHOU" }
        );
        ok &= passed;
    };
    step("ls", &mut || {
        rescue(&["ls", "resc", "2"]).is_some_and(|(s, o)| {
            s == Status::Ok
                && o.contains("Documentos Importantes/")
                && o.contains("link -> leiame.txt")
        })
    });
    step("ls htree", &mut || {
        rescue(&["ls", "resc", "2", "muitos"])
            .is_some_and(|(s, o)| s == Status::Ok && o.lines().count() == 300)
    });
    step("cat", &mut || {
        rescue(&["cat", "resc", "2", "Documentos Importantes/nota.txt"])
            .is_some_and(|(s, o)| s == Status::Ok && o == "ola do ext4\n")
    });
    step("cp", &mut || {
        rescue(&["cp", "resc", "2", "/dados/grande.bin", "grande4.bin"])
            .is_some_and(|(s, _)| s == Status::Ok)
            && home_fs.read("grande4.bin") == Ok(big())
    });
    let _ = home_fs.remove("grande4.bin");
    if ok {
        gate::pass("RESCUE ext4");
    } else {
        gate::fail(
            "RESCUE ext4",
            "o app rescue não leu/copiou a partição ext4 como esperado",
        );
    }
}

// --- A3d ----------------------------------------------------------------------

pub fn a3d() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::fs::Fs;
    use sora_ntfs::Ntfs;
    use sora_parts::{Table, read_table};

    use crate::fs::home;
    use crate::{apps, storage};

    let big = || (0..300_000).map(|i| (i % 251) as u8).collect::<Vec<u8>>();

    // 1. O kernel lê a partição 3 (NTFS) do disco `resc` com o mesmo crate do app.
    let resc = storage::disks().into_iter().find(|d| d.name == "resc");
    let part = resc.as_ref().and_then(|d| {
        match read_table(d.sectors, |lba, n| storage::read(d.id, lba, n)) {
            Ok(Table::Mbr(p)) => p.into_iter().find(|p| p.index == 3).map(|p| (d.id, p)),
            _ => None,
        }
    });
    let ntfs_ok = part.is_some_and(|(disk, p)| {
        let dev = PartDev {
            disk,
            start: p.first_lba,
            sectors: p.sectors(),
        };
        let Ok(mut fs) = Ntfs::mount(dev) else {
            return false;
        };
        fs.label() == "SORANTFS"
            && fs.list("/muitos").is_ok_and(|l| l.len() == 300)
            && fs.list("/links").is_ok_and(|l| l.len() == 31)
            && fs.read_file("/dados/grande.bin", 1 << 20) == Ok(big())
            && fs
                .read_file("/dados/esparso.bin", 2 << 20)
                .is_ok_and(|d| d.len() == 1_048_582 && d.ends_with(b"fim!\n\n"))
    });
    if ntfs_ok {
        gate::pass("NTFS read");
    } else {
        gate::fail(
            "NTFS read",
            "partição NTFS do disco resc não foi lida como esperado",
        );
    }

    // 2. O app `rescue` com a partição NTFS.
    let rescue = |args: &[&str]| {
        let (m, w) = apps::load("/sys/apps/rescue").ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 4_000_000_000, opts).ok()?, 12000)?;
        Some((f.result.ok()?.status, f.term_output))
    };
    let mut home_fs = home::HomeFs;
    let _ = home_fs.remove("grandent.bin");
    let mut ok = true;
    let mut step = |name: &str, run: &mut dyn FnMut() -> bool| {
        let t0 = crate::arch::apic::ticks();
        let passed = run();
        let ms = (crate::arch::apic::ticks() - t0) * (1000 / crate::arch::apic::HZ);
        kprintln!(
            "rescue ntfs: {name} → {} ({ms} ms)",
            if passed { "ok" } else { "FALHOU" }
        );
        ok &= passed;
    };
    step("ls", &mut || {
        rescue(&["ls", "resc", "3"]).is_some_and(|(s, o)| {
            s == Status::Ok && o.contains("Documentos Importantes/") && o.contains("links/")
        })
    });
    step("cat (sem maiúsculas, acento)", &mut || {
        rescue(&["cat", "resc", "3", "documentos importantes/relatório.txt"])
            .is_some_and(|(s, o)| s == Status::Ok && o == "acentuação: ção\n")
    });
    step("cp", &mut || {
        rescue(&["cp", "resc", "3", "/dados/grande.bin", "grandent.bin"])
            .is_some_and(|(s, _)| s == Status::Ok)
            && home_fs.read("grandent.bin") == Ok(big())
    });
    let _ = home_fs.remove("grandent.bin");
    if ok {
        gate::pass("RESCUE ntfs");
    } else {
        gate::fail(
            "RESCUE ntfs",
            "o app rescue não leu/copiou a partição NTFS como esperado",
        );
    }
}

// --- C6b ----------------------------------------------------------------------

pub fn c6b() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_host_common::gfx::{EventKind, InputEvent};

    use crate::fs::vfs;
    use crate::gui::{self, Hit};
    use crate::input::{inject_button, inject_move, scale};
    use crate::{apps, sched};

    // 1. Escala do tablet (0..=32767) para a tela.
    let scale_ok = scale(0, 0, 32767, 1280) == 0
        && scale(32767, 0, 32767, 1280) == 1279
        && scale(16384, 0, 32767, 1280) == 639
        && scale(99999, 0, 32767, 800) == 799;
    if scale_ok {
        gate::pass("INPUT pointer");
    } else {
        gate::fail("INPUT pointer", "escala do tablet para a tela errada");
    }

    // 2. Cursor aparece e devolve exatamente o que estava embaixo.
    if gui::cursor_selftest(100, 100) {
        gate::pass("GUI cursor");
    } else {
        gate::fail(
            "GUI cursor",
            "o cursor não foi desenhado ou não restaurou o fundo",
        );
    }

    // 3. Conformance do clique com `input.wait`, em ring 3.
    let pointer = vfs::read("/sys/conformance/a1/pointer.wasm").ok().and_then(|wasm| {
        let m = Manifest::parse(
            "name = \"conf-ptr\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"input\"]",
        )
        .ok()?;
        let click = InputEvent {
            kind: EventKind::PointerDown,
            surface: 1,
            code: 1,
            x: 10,
            y: 20,
        };
        let f = apps::wait(apps::spawn_with_events(m, wasm, 5_000_000, alloc::vec![click]).ok()?, 3000)?;
        f.result.ok()
    });
    let conf_ok = pointer.is_some_and(|r| {
        r.status == Status::Ok
            && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>() == ["clique ok", "fim"]
    });
    if conf_ok {
        gate::pass("CONF pointer");
    } else {
        gate::fail(
            "CONF pointer",
            "clique com input.wait divergiu da Linux Edition",
        );
    }

    // 4. Caminho inteiro: o app `paint` aberto, o ponteiro injetado como se
    //    viesse do tablet: traço de (10,10) a (30,10), depois clique no ×.
    let route = (|| {
        let (m, w) = apps::load("/sys/apps/paint").ok()?;
        let job = apps::spawn(m, w, 200_000_000).ok()?;
        let task = apps::task_of(job)?;
        // Espera a janela aparecer (superfície 1).
        let mut rect = None;
        for _ in 0..500 {
            rect = gui::window_rect(task, 1);
            if rect.is_some() {
                break;
            }
            sched::sleep_ticks(1);
        }
        let (wx, wy, _, _) = rect?;
        // A janela só aparece (e recebe o ponteiro) depois do primeiro quadro dela.
        for _ in 0..500 {
            if gui::hit_test(wx + 10, wy + 10).is_some() {
                break;
            }
            sched::sleep_ticks(1);
        }
        let (wx, wy, _, _) = gui::window_rect(task, 1)?;
        // Botão × da barra de título: o último da barra (34×28, a 6 px da direita).
        let (fx, fy, fw, _) = gui::frame_rect(task, 1)?;
        let (cx, cy) = ((fx + fw - 23) as usize, (fy + 19) as usize);
        let hit_ok = gui::hit_test(wx + 10, wy + 10) == Some((task, 1, Hit::Content(10, 10)))
            && gui::hit_test(cx, cy) == Some((task, 1, Hit::Close));
        inject_move(wx + 10, wy + 10);
        inject_button(1, true);
        sched::sleep_ticks(5);
        inject_move(wx + 30, wy + 10);
        sched::sleep_ticks(5);
        inject_button(1, false);
        sched::sleep_ticks(5);
        // Botão × da barra de título → `close` → o app termina.
        inject_move(cx, cy);
        inject_button(1, true);
        inject_button(1, false);
        let f = apps::wait(job, 3000)?;
        let ok_status = f.result.as_ref().is_ok_and(|r| r.status == Status::Ok);
        let frame = f.frames.first()?;
        let px = |x: usize, y: usize| {
            let i = (y * frame.width as usize + x) * 4;
            [frame.pixels[i], frame.pixels[i + 1], frame.pixels[i + 2]]
        };
        kprintln!(
            "pointer: hit {hit_ok}, status ok {ok_status}, (20,10)={:?} (5,5)={:?}",
            px(20, 10),
            px(5, 5)
        );
        Some(
            hit_ok
                && ok_status
                && px(10, 10) == [0, 0, 0]
                && px(20, 10) == [0, 0, 0]
                && px(30, 10) == [0, 0, 0]
                && px(5, 5) == [255, 255, 255],
        )
    })();
    if route == Some(true) {
        gate::pass("GUI pointer route");
    } else {
        gate::fail(
            "GUI pointer route",
            "clique/arrasto/fechar não chegaram ao app paint como esperado",
        );
    }

    // 5. O × da janela de terminal encerra a sessão, como o comando `sair`.
    let term_close = (|| {
        let (m, w) = apps::load("/sys/apps/shell").ok()?;
        let job = apps::spawn_opts(m, w, 2_000_000_000, apps::Opts { term_input: None, ..apps::Opts::default() }).ok()?;
        let task = apps::task_of(job)?;
        let mut rect = None;
        for _ in 0..1000 {
            rect = gui::frame_rect(task, gui::TERM_ID);
            if rect.is_some_and(|r| gui::hit_test((r.0 + r.2 - 23) as usize, (r.1 + 19) as usize).is_some()) {
                break;
            }
            sched::sleep_ticks(1);
        }
        let (fx, fy, fw, _) = rect?;
        let (cx, cy) = ((fx + fw - 23) as usize, (fy + 19) as usize);
        let hit = gui::hit_test(cx, cy) == Some((task, gui::TERM_ID, Hit::Close));
        inject_move(cx, cy);
        inject_button(1, true);
        inject_button(1, false);
        let ended = apps::wait(job, 3000).is_some();
        kprintln!("term close: hit {hit}, terminou {ended}");
        Some(hit && ended)
    })();
    if term_close == Some(true) {
        gate::pass("GUI term close");
    } else {
        gate::fail("GUI term close", "o × da janela de terminal não encerrou o shell");
    }
}

// --- C10a ----------------------------------------------------------------------

/// Tamanho do disco de resgate de teste (`xtask::core::resc_image`): 64 MiB.
const RESC_SECTORS: u64 = 64 * 2048;

fn sata(devices: &[crate::drivers::pci::Device]) {
    use crate::drivers::{ahci, block};

    let s = ahci::probe(devices);
    kprintln!(
        "ahci: {} controladora(s), versão {:#x}, {} porta(s), {} disco(s)",
        s.controllers,
        s.version,
        s.ports,
        s.disks
    );
    if s.controllers > 0 && s.disks > 0 {
        gate::pass("AHCI init");
    } else {
        gate::fail("AHCI init", "nenhuma controladora AHCI com disco");
        return;
    }

    // IDENTIFY: o QEMU informa o modelo "QEMU HARDDISK" e o tamanho do disco.
    let id = ahci::disk_id(0);
    let sectors = ahci::disk_sectors(0);
    if id.as_ref().is_some_and(|(m, _)| m == "QEMU HARDDISK") && sectors == Some(RESC_SECTORS) {
        gate::pass("AHCI identify");
    } else {
        kprintln!("ahci identify: {id:?} {sectors:?}");
        gate::fail(
            "AHCI identify",
            "IDENTIFY não devolveu o modelo/tamanho esperados",
        );
    }

    // Leitura: setor 0 com o marcador; leitura longa (atravessa o buffer de
    // 128 setores) igual a leituras setor a setor; fora do disco é recusada.
    let disk = crate::drivers::virtio::disk_count();
    let read_ok = (|| {
        let mut s0 = [0u8; 512];
        block::read(disk, 0, &mut s0).ok()?;
        let magic = &s0[..8] == sora_fat32::testimg::MAGIC;
        let (start, n) = (2000u64, 300usize);
        let mut long = alloc::vec![0u8; n * 512];
        block::read(disk, start, &mut long).ok()?;
        let mut same = true;
        for k in [0usize, 127, 128, 255, 256, 299] {
            let mut one = [0u8; 512];
            block::read(disk, start + k as u64, &mut one).ok()?;
            same &= one[..] == long[k * 512..(k + 1) * 512];
        }
        let nonzero = long.iter().any(|&b| b != 0);
        let mut past = [0u8; 1024];
        let refused = block::read(disk, RESC_SECTORS - 1, &mut past).is_err();
        kprintln!(
            "ahci read: marcador {magic}, iguais {same}, dados {nonzero}, fora recusado {refused}"
        );
        Some(magic && same && nonzero && refused)
    })();
    let named = crate::storage::disks()
        .iter()
        .any(|d| d.name == "resc" && d.id as usize == disk);
    if read_ok == Some(true) && named {
        gate::pass("AHCI read");
    } else {
        gate::fail(
            "AHCI read",
            "leitura SATA divergiu (ou o disco resc não apareceu)",
        );
    }
}

// --- C10b ---------------------------------------------------------------------

/// Tamanho do disco de conformance (`sora_parts::conformance_image`): 4 MiB.
const CONF_SECTORS: u64 = 8192;

fn nvme(devices: &[crate::drivers::pci::Device]) {
    use crate::drivers::{ahci, block, nvme, virtio};

    let s = nvme::probe(devices);
    kprintln!(
        "nvme: {} controladora(s), versão {:#x}, {} namespace(s)",
        s.controllers,
        s.version,
        s.namespaces
    );
    if s.controllers > 0 && s.namespaces > 0 {
        gate::pass("NVME init");
    } else {
        gate::fail("NVME init", "nenhuma controladora NVMe com namespace");
        return;
    }

    // Identify: o xtask dá ao disco o número de série SORANVME.
    let id = nvme::disk_id(0);
    let sectors = nvme::disk_sectors(0);
    if id
        .as_ref()
        .is_some_and(|(m, s)| !m.is_empty() && s == "SORANVME")
        && sectors == Some(CONF_SECTORS)
    {
        gate::pass("NVME identify");
    } else {
        kprintln!("nvme identify: {id:?} {sectors:?}");
        gate::fail(
            "NVME identify",
            "Identify não devolveu a série/tamanho esperados",
        );
    }

    // Leitura: marcador no setor 0, leitura longa (vários comandos e listas de
    // PRP) igual a leituras setor a setor, fora do disco recusada.
    let disk = virtio::disk_count() + ahci::disk_count();
    let read_ok = (|| {
        let mut s0 = [0u8; 512];
        block::read(disk, 0, &mut s0).ok()?;
        let magic = &s0[..8] == sora_parts::CONFORMANCE_MAGIC;
        let (start, n) = (1u64, 300usize);
        let mut long = alloc::vec![0u8; n * 512];
        block::read(disk, start, &mut long).ok()?;
        let mut same = true;
        for k in [0usize, 7, 8, 127, 128, 255, 256, 299] {
            let mut one = [0u8; 512];
            block::read(disk, start + k as u64, &mut one).ok()?;
            same &= one[..] == long[k * 512..(k + 1) * 512];
        }
        // O setor 1 é o cabeçalho da GPT.
        let gpt = &long[..8] == b"EFI PART";
        let mut past = [0u8; 1024];
        let refused = block::read(disk, CONF_SECTORS - 1, &mut past).is_err();
        kprintln!("nvme read: marcador {magic}, gpt {gpt}, iguais {same}, fora recusado {refused}");
        Some(magic && gpt && same && refused)
    })();
    let named = crate::storage::disks()
        .iter()
        .any(|d| d.name == "conf" && d.id as usize == disk);
    if read_ok == Some(true) && named {
        gate::pass("NVME read");
    } else {
        gate::fail(
            "NVME read",
            "leitura NVMe divergiu (ou o disco conf não apareceu)",
        );
    }
}

// --- C10c-1 -------------------------------------------------------------------

fn usb(devices: &[crate::drivers::pci::Device]) {
    use crate::drivers::xhci;

    let s = xhci::probe(devices);
    kprintln!(
        "xhci: {} controladora(s), {} porta(s), {} conectada(s), {} dispositivo(s), noop {}",
        s.controllers,
        s.ports,
        s.connected,
        s.devices,
        s.noop
    );
    if s.controllers == 1 && s.noop {
        gate::pass("XHCI init");
    } else {
        gate::fail(
            "XHCI init",
            "controladora xHCI não ligou (ou o comando Noop não voltou)",
        );
        return;
    }
    // O pendrive do QEMU (`usb-storage`): 46f4:0001, mass storage bulk-only
    // com um endpoint bulk de entrada e um de saída.
    for d in xhci::devices() {
        kprintln!(
            "usb: porta {}, classe {:#x}, interface mass storage {:?}",
            d.port,
            d.class,
            d.storage.map(|m| m.interface)
        );
    }
    let stick = xhci::devices()
        .into_iter()
        .find(|d| d.vendor == 0x46f4 && d.product == 0x0001);
    let ok = stick.as_ref().is_some_and(|d| {
        d.storage.is_some_and(|m| {
            m.bulk_in & 0x80 != 0 && m.bulk_out & 0x80 == 0 && m.max_in > 0 && m.max_out > 0
        }) && d.config_value != 0
    });
    if ok {
        gate::pass("USB enum");
    } else {
        kprintln!("usb: {stick:?}");
        gate::fail(
            "USB enum",
            "o pendrive USB não foi enumerado como mass storage",
        );
    }
    usb_storage();

    // Teclado USB (C11b): o `usb-kbd` do QEMU configurado em boot protocol,
    // com os relatórios na fila (a tecla de verdade é testada no perfil
    // hardware, `HW usb keyboard`).
    if s.keyboards == 1 && xhci::keyboard_status().is_some() && xhci::poll_keyboard().is_empty() {
        gate::pass("USB keyboard");
    } else {
        gate::fail("USB keyboard", "o teclado USB não foi configurado");
    }

    // Hub (C11c): o teclado do QEMU fica atrás de um `usb-hub` (porta 1 dele).
    let devs = xhci::devices();
    let hub = devs.iter().find(|d| d.hub_ports > 0);
    let kbd = devs.iter().find(|d| d.keyboard.is_some());
    kprintln!(
        "usb hub: {:?} portas, teclado na rota {:?}",
        hub.map(|h| h.hub_ports),
        kbd.map(|k| k.route)
    );
    if s.hubs == 1 && hub.is_some() && kbd.is_some_and(|k| k.route == 1) {
        gate::pass("USB hub");
    } else {
        gate::fail(
            "USB hub",
            "o hub USB não foi configurado (ou o teclado atrás dele não apareceu)",
        );
    }
}

// --- C10c-2 -------------------------------------------------------------------

/// Tamanho do pendrive de teste (`xtask::core::usb_image`): 16 MiB.
const USB_SECTORS: u64 = 16 * 2048;

fn usb_storage() {
    use crate::drivers::{ahci, block, nvme, virtio, xhci};

    // INQUIRY (o QEMU responde "QEMU") e READ CAPACITY.
    let id = xhci::disk_id(0);
    let sectors = xhci::disk_sectors(0);
    kprintln!("usb storage: {id:?}, {sectors:?} setores");
    if id.as_ref().is_some_and(|(v, _)| v == "QEMU") && sectors == Some(USB_SECTORS) {
        gate::pass("USB storage");
    } else {
        gate::fail(
            "USB storage",
            "o pendrive não respondeu INQUIRY/READ CAPACITY como esperado",
        );
        return;
    }

    // Leitura pelo caminho de todos os discos: o setor n do pendrive começa
    // com n e é preenchido com n as u8 (o 0 tem o marcador).
    let disk = virtio::disk_count() + ahci::disk_count() + nvme::disk_count();
    let sector_ok =
        |n: u64, s: &[u8]| s[..8] == n.to_le_bytes() && s[8..].iter().all(|&b| b == n as u8);
    let read_ok = (|| {
        let mut s0 = [0u8; 512];
        block::read(disk, 0, &mut s0).ok()?;
        let magic = &s0[..8] == b"SORAUSB0";
        let (start, n) = (1000u64, 300usize);
        let mut long = alloc::vec![0u8; n * 512];
        block::read(disk, start, &mut long).ok()?;
        let pattern = long
            .chunks_exact(512)
            .enumerate()
            .all(|(k, s)| sector_ok(start + k as u64, s));
        let mut same = true;
        for k in [0usize, 127, 128, 255, 256, 299] {
            let mut one = [0u8; 512];
            block::read(disk, start + k as u64, &mut one).ok()?;
            same &= one[..] == long[k * 512..(k + 1) * 512];
        }
        let mut last = [0u8; 512];
        block::read(disk, USB_SECTORS - 1, &mut last).ok()?;
        let end = sector_ok(USB_SECTORS - 1, &last);
        let mut past = [0u8; 1024];
        let refused = block::read(disk, USB_SECTORS - 1, &mut past).is_err();
        kprintln!(
            "usb read: marcador {magic}, padrão {pattern}, iguais {same}, último {end}, fora recusado {refused}"
        );
        Some(magic && pattern && same && end && refused)
    })();
    let named = crate::storage::disks()
        .iter()
        .any(|d| d.name == "usb" && d.id as usize == disk);
    if read_ok == Some(true) && named {
        gate::pass("USB read");
    } else {
        gate::fail(
            "USB read",
            "leitura do pendrive divergiu (ou o disco usb não apareceu)",
        );
    }
}

// --- A4a ----------------------------------------------------------------------

/// `sora:app/ipc` + `proc.spawn`/`wait` em ring 3: o pai conversa com o app
/// `pong` por um canal (mesmas expectativas da Linux Edition).
pub fn a4a() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/a4a/parent.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-a4a\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?
            .result
            .ok()
    };
    let full = run("\"log\", \"proc\", \"ipc\"");
    let full_ok = full.as_ref().is_some_and(|r| {
        r.status == Status::Ok
            && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>()
                == [
                    "recebeu pong",
                    "filho terminou",
                    "canal fechado",
                    "ponta inválida: 2",
                    "app não encontrado: nada",
                ]
    });
    let denied =
        run("\"log\", \"proc\"").is_some_and(|r| r.status == Status::CapabilityDenied("ipc"));
    if full_ok && denied {
        gate::pass("CONF a4a");
    } else {
        kprintln!("conf a4a: {full:?} / sem capability ok? {denied}");
        gate::fail("CONF a4a", "a conformance A4a divergiu da Linux Edition");
    }
}

// --- A4b ----------------------------------------------------------------------

/// `sora:app/wm` em ring 3, contra o compositor de verdade (mesmas
/// expectativas da Linux Edition).
pub fn a4b() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/a4b/wm.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-a4b\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?
            .result
            .ok()
    };
    let full = run("\"log\", \"gfx\", \"wm\"");
    let full_ok = full.as_ref().is_some_and(|r| {
        r.status == Status::Ok
            && r.logs.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>()
                == [
                    "a área de trabalho já existe",
                    "1 janela: janela",
                    "foco ok",
                    "janela inexistente: 9999",
                    "0 janelas",
                ]
    });
    let denied =
        run("\"log\", \"gfx\"").is_some_and(|r| r.status == Status::CapabilityDenied("wm"));
    // Depois que o app terminou, a área de trabalho dele sumiu do compositor.
    let (w, h) = crate::gui::screen_size();
    let gone =
        crate::gui::hit_test(w as usize - 2, h as usize - 2).is_none_or(|(_, id, _)| id != 1);
    kprintln!(
        "conf a4b: tela {w}x{h}, sem capability ok {denied}, área de trabalho liberada {gone}"
    );
    if full_ok && denied && w > 0 && h > 0 {
        gate::pass("CONF a4b");
    } else {
        kprintln!("conf a4b: {full:?}");
        gate::fail("CONF a4b", "a conformance A4b divergiu da Linux Edition");
    }
}

// --- A4b-2 --------------------------------------------------------------------

/// O shell do sistema (sora-wm): Alt+F1 abre o lançador, digitar "pai" filtra, Enter inicia o
/// Paint (pelo `inputd`), o Paint aparece na lista de janelas e Alt+F4 o fecha.
pub fn desktop() {
    use sora_host_common::gfx::EventKind::{KeyDown, KeyUp};

    use crate::{gui, input, sched};

    let wait_until = |ticks: u64, cond: &mut dyn FnMut() -> bool| {
        for _ in 0..ticks {
            if cond() {
                return true;
            }
            sched::sleep_ticks(1);
        }
        cond()
    };
    let tap = |hid: u32| {
        input::route_key(KeyDown, hid);
        input::route_key(KeyUp, hid);
    };
    gui::start();
    let leftovers = gui::wm_list().len();
    // Alt+F1: lançador; "pai"; Enter.
    input::route_key(KeyDown, 0xE2);
    tap(0x3A);
    input::route_key(KeyUp, 0xE2);
    for hid in [0x13, 0x04, 0x0C] {
        tap(hid);
    }
    tap(0x28);
    let opened = wait_until(1500, &mut || gui::wm_list().iter().any(|w| w.app == "paint"));
    // O foco só vai à janela depois do primeiro quadro dela.
    let focused = opened && wait_until(1500, &mut || gui::focused().is_some());
    // Alt+F4 fecha a janela em foco (o Paint): o motor pede o fechamento e o app termina.
    let mut closed = false;
    for _ in 0..3 {
        if !focused || closed {
            break;
        }
        input::route_key(KeyDown, 0xE2);
        tap(0x3D);
        input::route_key(KeyUp, 0xE2);
        closed = wait_until(500, &mut || gui::wm_list().iter().all(|w| w.app != "paint"));
    }
    kprintln!("desktop: janelas antes {leftovers}, paint aberto {opened}, fechado {closed}");
    if opened && closed {
        gate::pass("DESKTOP shell");
    } else {
        gate::fail("DESKTOP shell", "o lançador do shell não abriu/fechou o Paint");
    }
}

// --- C10d ---------------------------------------------------------------------

/// W^X no kernel: NXE e WP ligados, nenhuma folha gravável e executável,
/// código executável e não gravável, dados e heap com NX.
pub fn wx() {
    use core::sync::atomic::{AtomicU64, Ordering};

    use x86_64::structures::paging::PageTableFlags as F;

    use crate::mm::{self, wx};

    static DATA: AtomicU64 = AtomicU64::new(1);
    let heap = alloc::boxed::Box::new(0u64);
    let a = wx::audit(None);
    let code = wx::flags_of(wx as *const () as usize as u64);
    let data = wx::flags_of(&DATA as *const _ as u64);
    let heap_f = wx::flags_of(&*heap as *const u64 as u64);
    DATA.fetch_add(1, Ordering::Relaxed);
    let code_ok = code.is_some_and(|f| !f.contains(F::WRITABLE) && !f.contains(F::NO_EXECUTE));
    let data_ok = data.is_some_and(|f| f.contains(F::WRITABLE) && f.contains(F::NO_EXECUTE));
    let heap_ok = heap_f.is_some_and(|f| f.contains(F::WRITABLE) && f.contains(F::NO_EXECUTE));
    kprintln!(
        "wx: cpu {}, {} folhas ({} executáveis), {} W+X, {} corrigidas no boot; código {code_ok}, dados {data_ok}, heap {heap_ok}",
        wx::cpu_ok(),
        a.leaves,
        a.exec,
        a.wx,
        mm::WX_FIXED.load(Ordering::Relaxed)
    );
    if wx::cpu_ok() && a.wx == 0 && a.leaves > 0 && code_ok && data_ok && heap_ok {
        gate::pass("MM wx");
    } else {
        gate::fail(
            "MM wx",
            "página do kernel gravável e executável (ou NXE/WP desligados)",
        );
    }
}

// --- C10e-1 -------------------------------------------------------------------

/// Acorda as CPUs de aplicação: todas as da MADT têm de subir, com APIC ids
/// distintos. (O xtask roda o QEMU com 4 CPUs.)
/// Boot de uso real: sobe as outras CPUs, sem o teste de tarefas nelas (`smp_sched`).
pub fn smp_fast() {
    let r = crate::smp::start_aps();
    kprintln!("smp: {} CPU(s) na MADT, {} AP(s) no ar", r.cpus, r.online);
}

pub fn smp() {
    let r = crate::smp::start_aps();
    kprintln!(
        "smp: {} CPU(s) na MADT, {} AP(s) no ar, APIC ids {:?}{}",
        r.cpus,
        r.online,
        r.apic_ids,
        r.error
            .map(|e| alloc::format!(" — {e}"))
            .unwrap_or_default()
    );
    let mut ids = r.apic_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    let distinct = ids.len() == r.apic_ids.len();
    if r.error.is_none()
        && r.cpus >= 2
        && r.online + 1 == r.cpus
        && r.apic_ids.len() == r.cpus
        && distinct
    {
        gate::pass("SMP boot");
    } else {
        gate::fail("SMP boot", "nem todas as CPUs da MADT subiram");
    }
    smp_sched();
}

static SMP_MASK: AtomicU64 = AtomicU64::new(0);
static SMP_DONE: AtomicU64 = AtomicU64::new(0);
const SMP_TASKS: u64 = 4;

/// Gira por 30 ticks anotando em que CPUs rodou.
fn smp_spin() {
    let end = apic::ticks() + 30;
    let mut mask = 0u64;
    while apic::ticks() < end {
        mask |= 1 << (crate::smp::cpu_index() % 64);
        core::hint::spin_loop();
    }
    SMP_MASK.fetch_or(mask, Ordering::SeqCst);
    SMP_DONE.fetch_add(1, Ordering::SeqCst);
}

/// C10e-2: tarefas de kernel rodam nas APs (escalonador por CPU).
fn smp_sched() {
    let cpus = crate::smp::cpu_count();
    let mut spawned = 0;
    for _ in 0..SMP_TASKS {
        if sched::spawn("smp-spin", smp_spin).is_ok() {
            spawned += 1;
        }
    }
    for _ in 0..300 {
        if SMP_DONE.load(Ordering::SeqCst) >= spawned {
            break;
        }
        sched::sleep_ticks(1);
    }
    let done = SMP_DONE.load(Ordering::SeqCst);
    let mask = SMP_MASK.load(Ordering::SeqCst);
    let used = mask.count_ones() as usize;
    kprintln!(
        "smp sched: {done}/{SMP_TASKS} tarefas, rodaram nas CPUs {mask:#b} ({used} de {cpus}); CPUs com tarefas até agora {:#b}",
        sched::cpus_used()
    );
    if spawned == SMP_TASKS && done == SMP_TASKS && cpus >= 2 && used >= 2 {
        gate::pass("SMP sched");
    } else {
        gate::fail("SMP sched", "as tarefas não rodaram em mais de uma CPU");
    }
}

/// C10e-2: processos de usuário (apps) também rodaram nas APs.
pub fn smp_apps() {
    let mask = sched::user_cpus();
    kprintln!(
        "smp apps: processos rodaram nas CPUs {mask:#b} ({} de {}), {} trocas de contexto",
        mask.count_ones(),
        crate::smp::cpu_count(),
        sched::switches()
    );
    if mask.count_ones() >= 2 {
        gate::pass("SMP apps");
    } else {
        gate::fail("SMP apps", "processos só rodaram numa CPU");
    }
}

// --- C7 + A5 ------------------------------------------------------------------

/// Conformance A5 (`sora:app/webgpu`) e o triângulo desenhado pela GPU de
/// software do runtime de apps (ring 3). O mesmo `.wasm` e os mesmos logs da
/// Linux Edition.
pub fn a5() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::{apps, gui};
    use crate::fs::vfs;

    let run = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/a5/triangle.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-a5\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 50_000_000).ok()?, 6000)
    };
    let started = crate::arch::apic::ticks();
    let mapped0 = gui::mapped_commits();
    let full = run("\"log\", \"gfx\", \"gpu\"");
    let gpu_mapped = gui::mapped_commits() - mapped0;
    let ms = (crate::arch::apic::ticks() - started) * 10;
    let logs: Vec<alloc::string::String> = full
        .as_ref()
        .and_then(|f| f.result.as_ref().ok())
        .map(|r| r.logs.iter().map(|(_, m)| m.clone()).collect())
        .unwrap_or_default();
    let status = full
        .as_ref()
        .and_then(|f| f.result.as_ref().ok())
        .map(|r| r.status.clone());
    // O quadro que o `present` entregou ao compositor (32x32, BGRA8).
    let frame_ok = full.as_ref().is_some_and(|f| {
        f.frames.iter().any(|fr| {
            fr.width == 32
                && fr.height == 32
                && fr.pixels.get(..4) == Some(&[0, 0, 0, 255][..])
                && fr.pixels.get((18 * 32 + 16) * 4..(18 * 32 + 16) * 4 + 4)
                    != Some(&[0, 0, 0, 255][..])
        })
    });
    kprintln!(
        "gpu: triângulo 32x32 pela GPU de software em {ms} ms, quadro conferido {frame_ok}, logs {logs:?}"
    );
    // A textura foi direto para o buffer compartilhado com o compositor (sem cópia do runtime).
    kprintln!("gpu: {gpu_mapped} quadro(s) da textura pelo swapchain compartilhado");
    if gpu_mapped >= 1 {
        gate::pass("GPU mapped");
    } else {
        gate::fail("GPU mapped", "o present da textura não usou o buffer compartilhado com o compositor");
    }
    if logs.iter().any(|l| l == "triângulo ok") && frame_ok {
        gate::pass("GPU sw-triangle");
    } else {
        gate::fail("GPU sw-triangle", "o triângulo não saiu como esperado");
    }
    let expected = [
        "sem device: chame request-device",
        "erro de WGSL",
        "triângulo ok",
        "present ok",
        "draw sem set-pipeline",
        "textura destruída",
    ];
    let denied = run("\"log\", \"gfx\"")
        .and_then(|f| f.result.ok())
        .is_some_and(|r| r.status == Status::CapabilityDenied("gpu"));
    kprintln!("conf a5: status {status:?}, sem capability ok {denied}");
    if status == Some(Status::Ok) && logs == expected && denied {
        gate::pass("CONF a5");
    } else {
        gate::fail("CONF a5", "a conformance A5 divergiu da Linux Edition");
    }
}

/// O app `cube` (demo 3D da A5): desenha alguns quadros pela GPU de software
/// e os mostra numa janela.
pub fn gpu_demo() {
    use sora_appvm::Status;

    use crate::apps;

    const FRAMES: u32 = 3;
    let job = apps::load("/sys/apps/cube").and_then(|(m, w)| {
        apps::spawn_opts(
            m,
            w,
            2_000_000_000,
            apps::Opts {
                args: alloc::vec![alloc::format!("{FRAMES}")],
                ..apps::Opts::default()
            },
        )
    });
    let done = job.ok().and_then(|j| apps::wait(j, 60_000));
    let report = done.as_ref().and_then(|f| f.result.as_ref().ok());
    let logs: Vec<&str> = report
        .map(|r| r.logs.iter().map(|(_, m)| m.as_str()).collect())
        .unwrap_or_default();
    let frame = done.as_ref().and_then(|f| {
        f.frames
            .iter()
            .find(|fr| fr.width == 256 && fr.height == 192)
    });
    // O cubo está no meio da imagem: o centro não é a cor de fundo.
    let drawn = frame.is_some_and(|fr| {
        let center = (96 * 256 + 128) * 4;
        fr.presents >= FRAMES && fr.pixels.get(center..center + 4) != fr.pixels.get(..4)
    });
    kprintln!(
        "cube: {:?}, {}, logs {logs:?}",
        report.map(|r| r.status.clone()),
        if drawn {
            "cubo no centro da janela"
        } else {
            "sem cubo"
        }
    );
    if report.is_some_and(|r| r.status == Status::Ok) && drawn {
        gate::pass("GPU demo");
    } else {
        gate::fail("GPU demo", "o app cube não desenhou");
    }
}

// --- C9: sysimg assinada e boot A/B ------------------------------------------------

/// Assinatura da imagem, escolha de slot e instalação de uma atualização no
/// slot inativo (o disco do sistema roda com `snapshot=on` nos gates: o que
/// for gravado some ao desligar).
pub fn c9() {
    use crate::fs::sysimg;
    use sora_sysimg::boot::{self, Control, MAX_TRIES};

    // --- UPD signature -------------------------------------------------------
    let state = sysimg::boot_state();
    let header = sysimg::header();
    kprintln!(
        "upd: boot {:?}, geração {:?}, chave de {}",
        state,
        header.map(|h| h.generation),
        sysimg::SYSIMG_KEY_NAME
    );
    let sector = header.map(|h| h.encode());
    let checks = sector.map(|good| {
        let keys = sysimg::SYSIMG_KEYS;
        let ok = sora_sysimg::verify_header(&good, keys).is_ok();
        let mut tampered = good;
        tampered[64] ^= 1; // geração
        let tamper =
            sora_sysimg::verify_header(&tampered, keys) == Err(sora_sysimg::Error::BadSignature);
        // Assinada com uma chave descartável: o kernel não a conhece.
        let mut foreign = sora_sysimg::Header::parse(&good).expect("cabeçalho válido");
        sora_sysimg::sign_header(&mut foreign, &[0x5A; 32]);
        let unknown = sora_sysimg::verify_header(&foreign.encode(), keys)
            == Err(sora_sysimg::Error::UnknownKey);
        let mut v1 = good;
        v1[..8].copy_from_slice(sora_sysimg::MAGIC_V1);
        let unsigned = sora_sysimg::verify_header(&v1, keys) == Err(sora_sysimg::Error::Unsigned);
        (ok, tamper, unknown, unsigned)
    });
    kprintln!("upd: assinatura (ok, alterada, chave estranha, v1) = {checks:?}");
    if checks == Some((true, true, true, true)) {
        gate::pass("UPD signature");
    } else {
        gate::fail(
            "UPD signature",
            "a verificação da assinatura não se comportou",
        );
    }

    // --- UPD slots -------------------------------------------------------------
    let mut c = Control::new(4096, 1);
    let mut logic = c.choose() == Some(0);
    c.stage(1, 2);
    logic &= c.candidates().eq([1, 0]);
    for _ in 0..MAX_TRIES {
        logic &= c.choose() == Some(1);
        c.begin_attempt(1);
    }
    logic &= c.choose() == Some(0); // rollback
    let mut bad = c.encode();
    bad[20] ^= 1;
    logic &= Control::parse(&bad).is_err();
    let real = sysimg::control();
    let disk_ok = match (state, real) {
        (Some(sysimg::Boot::Slot { slot, .. }), Some(rc)) => rc.choose() == Some(slot),
        _ => false,
    };
    kprintln!("upd: lógica A/B {logic}, disco {real:?}");
    if logic && disk_ok {
        gate::pass("UPD slots");
    } else {
        gate::fail("UPD slots", "escolha de slot errada");
    }

    // --- UPD install -------------------------------------------------------------
    let Some(img) = sysimg::staged_update() else {
        gate::fail("UPD install", "nenhuma atualização no disco upd");
        return;
    };
    let current = header.map_or(0, |h| h.generation);
    let installed = sysimg::install(&img);
    let after = sysimg::control();
    let staged = match (&installed, after) {
        (Ok(i), Some(rc)) => {
            let s = rc.slots[i.slot];
            i.generation > current
                && rc.choose() == Some(i.slot)
                && s.tries == MAX_TRIES
                && !s.successful
                && s.generation == i.generation
        }
        _ => false,
    };
    // A mesma geração de novo: recusada (anti-rollback). Um byte trocado
    // num arquivo: recusada (hash), e nada muda no bloco de controle.
    let again = sysimg::install(&img).is_err();
    let mut tampered = img.clone();
    if let Ok((_, entries)) = sora_sysimg::verify_image(&img, crate::fs::sysimg::SYSIMG_KEYS)
        && let Some(e) = entries.iter().max_by_key(|e| e.len)
    {
        tampered[(e.offset + e.len / 2) as usize] ^= 0xFF;
    }
    let corrupt = sysimg::install(&tampered).is_err() && sysimg::control() == after;
    kprintln!(
        "upd: instalação {:?} (slot {}), depois {after:?}; mesma geração recusada {again}, alterada recusada {corrupt}",
        installed.map(|i| (i.generation, i.files)),
        installed.map_or('?', |i| boot::name(i.slot))
    );
    if staged && again && corrupt {
        gate::pass("UPD install");
    } else {
        gate::fail(
            "UPD install",
            "a atualização não foi instalada como esperado",
        );
    }
}

// --- C9b ----------------------------------------------------------------------

/// Porta do servidor HTTP de atualizações que o `xtask` sobe no host (igual a
/// `UPDATE_PORT` em `xtask/src/core.rs`). Serve `gen3.img`, `gen4.img` (as
/// gerações seguintes à do `update.img`) e `alterada.img` (um byte trocado).
pub const UPDATE_PORT: u16 = 47124;

/// Atualização pela rede: download no kernel (`UPD net`) e o app `update` em
/// ring 3 pela interface `sora:app/update` (`UPD app`).
pub fn c9b() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::Capability;

    use crate::update;

    let url = |name: &str| alloc::format!("http://{HOST}:{UPDATE_PORT}/{name}");
    let base = update::status().map(|s| s.generation).unwrap_or(0);

    // 1. Kernel: 404, imagem alterada, https, e a geração seguinte.
    let missing = update::install_url(&url("nada.img"));
    let before = crate::fs::sysimg::control();
    let altered = update::install_url(&url("alterada.img"));
    let altered_ok = altered.is_err() && crate::fs::sysimg::control() == before;
    let https = update::install_url("https://exemplo.org/x.img");
    let gen3 = update::install_url(&url("gen3.img"));
    let st = update::status();
    kprintln!(
        "upd net: 404 {missing:?}; alterada {altered:?}; https {:?}; gen3 {gen3:?}; estado {st:?}",
        https.as_ref().err()
    );
    let net_ok = missing.as_ref().is_err_and(|e| e.contains("404"))
        && altered_ok
        && https.is_err()
        && gen3.is_ok_and(|i| i.generation == base + 2 && i.slot == 1)
        && st.as_ref().is_ok_and(|s| s.staged == base + 2);
    if net_ok {
        gate::pass("UPD net");
    } else {
        gate::fail(
            "UPD net",
            "o download/instalação pela rede não fez o esperado",
        );
    }

    // 2. O app `update` (ring 3, capability `update`).
    let run = |args: &[&str], drop_cap: bool| {
        let (mut m, w) = crate::apps::load("/sys/apps/update").ok()?;
        if drop_cap {
            m.capabilities.retain(|c| *c != Capability::Update);
        }
        let opts = crate::apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(alloc::vec::Vec::new()),
            ..crate::apps::Opts::default()
        };
        let f = crate::apps::wait(
            crate::apps::spawn_opts(m, w, 200_000_000, opts).ok()?,
            12_000,
        )?;
        Some((f.result.ok()?.status, f.term_output))
    };
    let show = run(&[], false);
    let gen4_url = url("gen4.img");
    let install = run(&[&gen4_url], false);
    let bad = run(&[&url("alterada.img")], false);
    let denied = run(&[], true);
    let st = update::status();
    for (name, r) in [("estado", &show), ("instala", &install), ("alterada", &bad)] {
        if let Some((s, out)) = r {
            kprintln!("upd app {name}: {s:?}");
            for l in out.lines() {
                kprintln!("  | {l}");
            }
        } else {
            kprintln!("upd app {name}: não rodou");
        }
    }
    kprintln!(
        "upd app: sem capability {:?}, estado depois {st:?}",
        denied.as_ref().map(|d| &d.0)
    );
    let ok_out = |r: &Option<(Status, String)>| {
        r.as_ref()
            .filter(|(s, _)| *s == Status::Ok)
            .map(|(_, o)| o.clone())
    };
    let app_ok = ok_out(&show).is_some_and(|o| {
        o.contains(&alloc::format!("geração {base}"))
            && o.contains(&alloc::format!(
                "à espera do próximo boot: geração {}",
                base + 2
            ))
    }) && ok_out(&install)
        .is_some_and(|o| o.contains(&alloc::format!("geração {}", base + 3)))
        && bad
            .as_ref()
            .is_some_and(|(s, o)| *s != Status::Ok && o.contains("update:"))
        && denied
            .as_ref()
            .is_some_and(|(s, _)| *s == Status::CapabilityDenied("update"))
        && st.is_ok_and(|s| s.staged == base + 3);
    if app_ok {
        gate::pass("UPD app");
    } else {
        gate::fail("UPD app", "o app update não fez o esperado");
    }
}

/// Tamanho do disco em branco do instalador (`inst.img` no xtask): 240 MiB.
const INSTALL_DISK_SECTORS: u64 = 240 * 2048;

/// O que o instalador deixou no disco, lido pelo kernel: volume A/B na GPT (controle e slot A na
/// geração `base + 5`), ESP FAT32 com bootloader/kernel/boot.json e `/data` com as escolhas
/// escolhidas (`want`: idioma, teclado, fuso).
fn installed_on_disk(d: &sora_host_common::storage::DiskInfo, base: u64, want: (sora_host_common::settings::Language, sora_host_common::settings::Layout, i32)) -> Option<()> {
    use sora_host_common::settings::Prefs;
    use sora_parts::layout::Role;

    use crate::fs::sysimg::{self, Volume};
    use crate::fs::vfs::VibeDisk;
    use crate::storage;

    let idx = d.id as usize;
    // 1. O volume A/B está na GPT e o controle aponta para a imagem da geração do canal.
    let vol = sysimg::locate_gpt_volume(idx)?;
    let ctl = sysimg::read_control(vol).ok()?;
    let a = &ctl.slots[0];
    let boot = storage::partition(idx, Role::Control)?;
    if vol != (Volume { disk: idx, control: boot.first_lba }) || !a.successful || a.generation != base + 5 {
        return None;
    }
    let head = storage::read(d.id, a.offset, 1).ok()?;
    if sora_sysimg::Header::parse(&head).ok()?.generation != base + 5 {
        return None;
    }
    // 2. A ESP: FAT32 com bootloader, kernel (ELF) e boot.json.
    let esp = storage::partition(idx, Role::Esp)?;
    let mut fs = sora_fat32::Fat32::mount(PartDev { disk: d.id, start: esp.first_lba, sectors: esp.sectors() }).ok()?;
    let kernel = fs.read_file("/kernel-x86_64").ok()?;
    if kernel.len() < 100_000 || kernel[..4] != *b"\x7fELF" {
        return None;
    }
    if fs.read_file("/EFI/BOOT/BOOTX64.EFI").ok()?.len() < 1000 || fs.read_file("/boot.json").ok()?.is_empty() {
        return None;
    }
    // 3. O /data: sora-fs com as escolhas do usuário.
    let data = storage::partition(idx, Role::Data)?;
    let dev = VibeDisk::Part { disk: idx, first: data.first_lba, sectors: data.sectors() };
    let mut vfs = sora_fs::Fs::mount(dev, sora_fs::MountOptions::default()).ok()?;
    let text = vfs.read_file("/settings.cfg").ok()?;
    let got = Prefs::from_text(core::str::from_utf8(&text).ok()?);
    ((got.language, got.layout, got.utc_offset_min) == want).then_some(())
}

/// I5f (ADR-039): o app `install` (ring 3) baixa o repositório de teste (índice assinado + bootloader
/// + kernel + `boot.json` + imagem do canal `stable`) e instala num disco SATA em branco; o kernel
/// confere o resultado **lendo o disco**: o volume A/B achado pela GPT (I5e), a imagem do slot A, a
/// ESP com os três arquivos e o `/data` com as escolhas feitas (idioma, teclado, fuso).
#[allow(dead_code)] // gate desativado (ver `main.rs`)
pub fn install_write() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::settings::{Language, Layout};

    use crate::{storage, update};

    let base = update::status().map(|s| s.generation).unwrap_or(0);
    let disk = storage::disks().into_iter().find(|d| d.sectors == INSTALL_DISK_SECTORS && d.name.starts_with("sd"));
    let Some(d) = disk else {
        gate::fail("INSTALL write", "o disco em branco do instalador não apareceu");
        return;
    };
    let url = alloc::format!("http://{HOST}:{UPDATE_PORT}/");
    let args = [
        url.as_str(),
        "--disk",
        d.name.as_str(),
        "--language",
        "en",
        "--layout",
        "br-abnt2",
        "--utc-offset",
        "-180",
        "--yes",
    ];
    let ran = (|| {
        let (m, w) = crate::apps::load("/sys/apps/install").ok()?;
        let opts = crate::apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(alloc::vec::Vec::new()),
            ..crate::apps::Opts::default()
        };
        let f = crate::apps::wait(crate::apps::spawn_opts(m, w, 8_000_000_000, opts).ok()?, 120_000)?;
        Some((f.result.ok()?.status, f.term_output))
    })();
    if let Some((s, o)) = &ran {
        kprintln!("install: {s:?}");
        for l in o.lines() {
            kprintln!("  | {l}");
        }
    } else {
        kprintln!("install: o app não rodou");
    }
    let app_ok = ran.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o.contains("instalado no disco"));

    let disk_ok = installed_on_disk(&d, base, (Language::En, Layout::BrAbnt2, -180)).is_some();
    if app_ok && disk_ok {
        gate::pass("INSTALL write");
    } else {
        kprintln!("install: app {app_ok}, disco {disk_ok} ({d:?})");
        gate::fail("INSTALL write", "o instalador não deixou um sistema válido no disco");
    }
}

/// Gate `INSTALL gui` (I5g, ADR-039): o instalador de janela, dirigido por cliques e teclas reais,
/// instala no disco em branco `sd2` (já instalado pelo `INSTALL write`, então as escolhas são
/// outras: pt-BR, teclado US, Tóquio). A janela roda o `install` como filho e acompanha a saída.
#[allow(dead_code)] // gate desativado (ver `main.rs`)
pub fn install_gui() {
    use sora_host_common::gfx::{EventKind, InputEvent};
    use sora_host_common::settings::{Language, Layout};

    use crate::{settings, storage, update};

    let base = update::status().map(|s| s.generation).unwrap_or(0);
    let Some(d) = storage::disks().into_iter().find(|d| d.sectors == INSTALL_DISK_SECTORS && d.name.starts_with("sd")) else {
        gate::fail("INSTALL gui", "o disco do instalador não apareceu");
        return;
    };
    // A janela só oferece discos graváveis, na ordem de `install --list`; as setas descem até o `sd2`.
    let Some(downs) = storage::disks().iter().filter(|x| !x.read_only).position(|x| x.id == d.id) else {
        gate::fail("INSTALL gui", "o disco do instalador não é gravável");
        return;
    };
    let click = |x: i32, y: i32| InputEvent { kind: EventKind::PointerDown, surface: 1, code: 1, x, y };
    // Geometria da janela 660x480 (`libs/appkit/src/installer.rs`): botão "Avançar", cartões e fusos.
    let next = click(561, 443);
    let mut ev = typed(&alloc::format!("http://{HOST}:{UPDATE_PORT}/\n"));
    for _ in 0..downs {
        let key = |kind| InputEvent { kind, surface: 1, code: 0x51, x: 0, y: 0 };
        ev.push(key(EventKind::KeyDown));
        ev.push(key(EventKind::KeyUp));
    }
    ev.push(next);
    ev.push(click(250, 111)); // português
    ev.push(next);
    ev.push(click(250, 111)); // teclado US
    ev.push(next);
    ev.push(click(527, 269)); // Tóquio
    ev.push(next);
    ev.push(click(400, 262)); // "Entendo que o disco será apagado"
    ev.push(next); // Instalar
    let app = (|| {
        let (m, w) = crate::apps::load("/sys/apps/installer").ok()?;
        let mut ev = ev;
        ev.push(InputEvent { kind: EventKind::Close, surface: 1, code: 0, x: 0, y: 0 });
        let opts = crate::apps::Opts { args: alloc::vec![alloc::string::String::from("--selftest")], events: ev, ..crate::apps::Opts::default() };
        crate::apps::wait(crate::apps::spawn_opts(m, w, 8_000_000_000, opts).ok()?, 200_000)
    })();
    let logs = app.as_ref().map(app_logs).unwrap_or_default();
    for l in &logs {
        kprintln!("  | {l}");
    }
    let gui_ok = logs.iter().any(|l| l == "installer: passo Done")
        && logs.iter().any(|l| l.starts_with("installer: instalado no disco"))
        && app.as_ref().is_some_and(|f| frame_looks_drawn(f, 660, 480, 8));
    let disk_ok = installed_on_disk(&d, base, (Language::PtBr, Layout::Us, 540)).is_some();
    // A janela também mudou as preferências desta sessão: volta ao padrão dos gates.
    for (k, v) in [("theme", "dark"), ("layout", "us"), ("utc-offset", "0"), ("clock-24h", "true"), ("language", "pt-BR")] {
        let _ = settings::set(k, v);
    }
    if gui_ok && disk_ok {
        gate::pass("INSTALL gui");
    } else {
        kprintln!("install gui: janela {gui_ok}, disco {disk_ok} ({d:?})");
        gate::fail("INSTALL gui", "o instalador de janela não deixou um sistema válido no disco");
    }
}

/// Portas dos servidores HTTPS de teste (iguais a `TLS_OK_PORT`, `TLS_BAD_CA_PORT` e
/// `TLS_BAD_NAME_PORT` em `xtask/src/tls.rs`): certificado confiável, CA desconhecida, nome errado.
const TLS_OK: u16 = 47127;
const TLS_BAD_CA: u16 = 47128;
const TLS_BAD_NAME: u16 = 47130;

/// I6 (ADR-038): canais de atualização com índice assinado (`UPD channel`) e instalação da imagem
/// em partes por `https://` (`UPD https`). Roda depois do `c9b` (que deixa a geração `base+3`
/// à espera): o canal `stable` traz a geração `base+5` e o `testing` a `base+6`, ambos imagens
/// pequenas do xtask (`gen5.img`, `gen6.img`).
pub fn i6() {
    use alloc::string::String;

    use sora_appvm::Status;

    use crate::update;

    let http = |name: &str| alloc::format!("http://{HOST}:{UPDATE_PORT}/{name}");
    let base = update::status().map(|s| s.generation).unwrap_or(0);
    let run = |args: &[&str]| {
        let (m, w) = crate::apps::load("/sys/apps/update").ok()?;
        let opts = crate::apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(alloc::vec::Vec::new()),
            ..crate::apps::Opts::default()
        };
        let f = crate::apps::wait(crate::apps::spawn_opts(m, w, 4_000_000_000, opts).ok()?, 12_000)?;
        Some((f.result.ok()?.status, f.term_output))
    };
    let out_ok = |r: &Option<(Status, String)>, needle: &str| {
        r.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o.contains(needle))
    };
    let out_err = |r: &Option<(Status, String)>, needle: &str| {
        r.as_ref().is_some_and(|(s, o)| *s != Status::Ok && o.contains(needle))
    };
    let staged = || update::status().map(|s| s.staged).unwrap_or(0);
    let show = |name: &str, r: &Option<(Status, String)>| match r {
        Some((s, o)) => {
            kprintln!("upd {name}: {s:?}");
            for l in o.lines() {
                kprintln!("  | {l}");
            }
        }
        None => kprintln!("upd {name}: não rodou"),
    };

    // --- UPD channel: índice assinado por canal, por http ---------------------------------------
    let stable = run(&["check", &http("")]);
    let testing = run(&["check", "--channel", "testing", &http("")]);
    let nightly = run(&["check", "--channel", "nightly", &http("")]);
    show("check stable", &stable);
    show("check testing", &testing);
    show("check nightly", &nightly);
    // O sistema não confia no que o app baixou: índice adulterado, de outro canal, imagem que não
    // confere com o índice.
    let index = crate::net::http_get(&http("os-stable"), 64 * 1024, 3000).unwrap_or_default();
    let mut tampered = index.clone();
    if let Some(b) = tampered.get_mut(20) {
        *b ^= 1;
    }
    let tampered_r = update::check("stable", &tampered);
    let crossed_r = update::check("testing", &index);
    let good_r = update::check("stable", &index);
    let size = good_r.as_ref().ok().and_then(|t| t.split(' ').nth(2)?.parse::<u64>().ok()).unwrap_or(0);
    let before = crate::fs::sysimg::control();
    let wrong = update::image_begin(size)
        .and_then(|()| update::image_write(&alloc::vec![0u8; size as usize]))
        .and_then(|()| update::image_commit().map(|_| ()));
    let short = update::image_begin(size).and_then(|()| update::image_write(&[1, 2, 3])).and_then(|()| update::image_commit().map(|_| ()));
    let over = update::image_begin(4).and_then(|()| update::image_write(&[0; 5]));
    kprintln!("upd canal: adulterado {tampered_r:?}; cruzado {crossed_r:?}; ok {good_r:?}; hash {wrong:?}; curto {short:?}; passou {over:?}");
    // I5f: `files` lista os itens do índice assinado (a linha da imagem bate com a do `check`) e
    // recusa índice adulterado ou de outro canal.
    let files_r = update::files("stable", &index);
    let files_ok = files_r.as_ref().is_ok_and(|t| {
        let sha = good_r.as_ref().ok().and_then(|g| g.split(' ').nth(3).map(String::from)).unwrap_or_default();
        t.lines().any(|l| l.starts_with("sysimg ") && l.contains(sha.as_str()) && l.split(' ').count() == 4)
    }) && update::files("stable", &tampered).is_err()
        && update::files("testing", &index).is_err();
    kprintln!("upd files: {files_r:?} ok {files_ok}");
    let host_ok = files_ok
        && tampered_r.as_ref().is_err_and(|e| e.contains("recusado"))
        && crossed_r.as_ref().is_err_and(|e| e.contains("canal stable"))
        && good_r.as_ref().is_ok_and(|t| t.ends_with(" novo"))
        && wrong.as_ref().is_err_and(|e| e.contains("SHA-256"))
        && short.is_err()
        && over.is_err()
        && crate::fs::sysimg::control() == before
        && staged() == base + 3;
    // O app instala a geração do canal stable; depois disso o canal está em dia.
    let upgrade = run(&["upgrade", &http("")]);
    let again = run(&["check", &http("")]);
    show("upgrade stable", &upgrade);
    show("check de novo", &again);
    let channel_ok = out_ok(&stable, &alloc::format!("geração {} disponível", base + 5))
        && out_ok(&testing, &alloc::format!("geração {} disponível", base + 6))
        && out_err(&nightly, "canal desconhecido")
        && host_ok
        && out_ok(&upgrade, &alloc::format!("geração {}", base + 5))
        && out_ok(&again, "em dia")
        && staged() == base + 5;
    if channel_ok {
        gate::pass("UPD channel");
    } else {
        gate::fail("UPD channel", "os canais de atualização não fizeram o esperado");
    }

    // --- UPD https: o app baixa por TLS e entrega em partes ---------------------------------------
    let https = |port: u16| alloc::format!("https://{HOST}:{port}/");
    let bad_ca = run(&["upgrade", "--channel", "testing", &https(TLS_BAD_CA)]);
    let bad_name = run(&["upgrade", "--channel", "testing", &https(TLS_BAD_NAME)]);
    let unchanged = staged() == base + 5;
    let ok = run(&["upgrade", "--channel", "testing", &https(TLS_OK)]);
    show("https CA desconhecida", &bad_ca);
    show("https nome errado", &bad_name);
    show("https upgrade testing", &ok);
    let https_ok = bad_ca.as_ref().is_some_and(|(s, _)| *s != Status::Ok)
        && bad_name.as_ref().is_some_and(|(s, _)| *s != Status::Ok)
        && unchanged
        && out_ok(&ok, &alloc::format!("geração {}", base + 6))
        && staged() == base + 6;
    if https_ok {
        gate::pass("UPD https");
    } else {
        gate::fail("UPD https", "a atualização por https não fez o esperado");
    }
}

/// W1: o wasmtime sem `std`, em ring 3, carrega um `.cwasm` compilado antes (AOT) e o executa
/// (`W1 aot`); traps de verdade (divisão por zero, `unreachable`, memória fora do limite)
/// voltam como erro e a instância segue viva (`W1 traps`).
pub fn w1() {
    use crate::process::{self, Spawn};

    let run = || -> Result<alloc::string::String, alloc::string::String> {
        let elf = crate::fs::vfs::read("/sys/bin/aotprobe").map_err(|_| "sonda ausente")?;
        let cwasm = crate::fs::vfs::read("/sys/w1/probe.cwasm").map_err(|_| ".cwasm ausente")?;
        let image = process::elf::load(&elf, 1024 * 1024)?;
        let task = process::spawn_image(
            "aotprobe",
            &image,
            Spawn {
                input: Some(cwasm),
                label: "aotprobe".into(),
                ..Spawn::default()
            },
        )?;
        let done = process::wait(task, 3000).ok_or("a sonda não terminou")?;
        for l in &done.logs {
            kprintln!("[aotprobe] {l}");
        }
        let out = done
            .output
            .ok_or_else(|| alloc::format!("sem resultado ({:?})", done.exit))?;
        Ok(alloc::string::String::from_utf8_lossy(&out).into_owned())
    };
    match run() {
        Ok(text) => {
            kprintln!("w1: {text}");
            let has = |s: &str| text.contains(s);
            if has("ring=3") && has("fib30=832040") {
                gate::pass("W1 aot");
            } else {
                gate::fail("W1 aot", "o .cwasm não rodou em ring 3 como esperado");
            }
            if has("div0=IntegerDivisionByZero")
                && has("unreachable=UnreachableCodeReached")
                && has("oob=MemoryOutOfBounds")
                && has("depois=Some(55)")
            {
                gate::pass("W1 traps");
            } else {
                gate::fail("W1 traps", "as traps do código AOT não chegaram como esperado");
            }
        }
        Err(e) => {
            kprintln!("w1: {e}");
            gate::fail("W1 aot", "a sonda AOT não executou");
            gate::fail("W1 traps", "a sonda AOT não executou");
        }
    }
}

/// W1b: apps da imagem rodam como código nativo (`.cwasm`) no runtime wasmtime; o nativo só vale da
/// `sysimg`; e é bem mais rápido que o interpretador.
pub fn w1b() {
    use sora_appvm::Status;

    use crate::apps;

    // AOT load: o `gradient` da imagem vem como `.cwasm` e apresenta os mesmos 8 quadros.
    let run = |code: Vec<u8>, m: sora_host_common::Manifest| {
        let t0 = crate::arch::apic::ticks();
        let f = apps::spawn(m, code, 500_000_000)
            .ok()
            .and_then(|job| apps::wait(job, 6000));
        (f, crate::arch::apic::ticks() - t0)
    };
    let native = apps::load("/sys/apps/gradient");
    let is_native = native.as_ref().is_ok_and(|(_, c)| apps::is_native(c));
    let (m, code) = native.unwrap_or_else(|_| unreachable!());
    let wasm = crate::fs::vfs::read("/sys/apps/gradient/gradient.wasm").unwrap_or_default();
    let (nf, nticks) = run(code, m.clone());
    let n_ok = nf.as_ref().is_some_and(|f| {
        matches!(f.result.as_ref().map(|r| &r.status), Ok(Status::Ok))
            && f.frames.first().is_some_and(|fr| fr.presents == 8)
    });
    if is_native && n_ok {
        gate::pass("AOT load");
    } else {
        gate::fail("AOT load", "o gradient nativo (.cwasm) não rodou como esperado");
    }

    // AOT reject: fora da sysimg o `.cwasm` não é aceito.
    if apps::native_allowed("/sys/apps/x")
        && !apps::native_allowed("/home/x")
        && !apps::native_allowed("/data/x")
        && !apps::native_allowed("/sysx/apps")
    {
        gate::pass("AOT reject");
    } else {
        gate::fail("AOT reject", "o kernel aceitaria código nativo fora da sysimg");
    }

    // AOT perf: o mesmo app no interpretador. Soma de 3 execuções de cada (o tick é de 10 ms e a
    // criação do processo entra na conta), com folga: o limite é 1,5x.
    let native_code = apps::load("/sys/apps/gradient").map(|(_, c)| c).unwrap_or_default();
    let (mut ntotal, mut wtotal) = (nticks, 0);
    let (_wf, w) = run(wasm.clone(), m.clone());
    wtotal += w;
    for _ in 0..2 {
        ntotal += run(native_code.clone(), m.clone()).1;
        wtotal += run(wasm.clone(), m.clone()).1;
    }
    kprintln!("aot: gradient nativo {ntotal} ticks, interpretado {wtotal} ticks (3 execuções)");
    if ntotal > 0 && wtotal * 2 >= ntotal * 3 {
        gate::pass("AOT perf");
    } else {
        gate::fail("AOT perf", "o código nativo não é ao menos 1,5x mais rápido");
    }
}

/// F1: o sora-fs no kernel — queda de energia em cada fronteira de gravação deixa o volume
/// montável, com `fsck` limpo e num dos estados já confirmados (commit atômico).
pub fn f1() {
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec;
    use core::cell::RefCell;

    use sora_fs::{BlockDevice, FormatOptions, Fs, MemDevice, MountOptions};

    /// Registra cada gravação (lba + dados) para reconstruir a imagem em qualquer corte.
    struct LogDev {
        inner: MemDevice,
        log: RefCell<Vec<(u64, Vec<u8>)>>,
    }
    impl BlockDevice for LogDev {
        fn block_size(&self) -> usize {
            self.inner.block_size()
        }
        fn num_blocks(&self) -> u64 {
            self.inner.num_blocks()
        }
        fn read_only(&self) -> bool {
            false
        }
        fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> sora_fs::Result<()> {
            self.inner.read_blocks(lba, buf)
        }
        fn write_blocks(&self, lba: u64, buf: &[u8]) -> sora_fs::Result<()> {
            self.log.borrow_mut().push((lba, buf.to_vec()));
            self.inner.write_blocks(lba, buf)
        }
        fn flush(&self) -> sora_fs::Result<()> {
            self.inner.flush()
        }
    }

    type Snap = BTreeMap<String, usize>;
    fn snapshot<D: BlockDevice>(fs: &mut Fs<D>) -> Option<Snap> {
        let mut m = Snap::new();
        for e in fs.read_dir(sora_fs::ROOT_INO).ok()? {
            let size = fs.stat(e.ino).ok()?.size as usize;
            m.insert(String::from(e.name()), size);
        }
        Some(m)
    }

    const SIZE: u64 = 1 << 20;
    let base = MemDevice::new(SIZE);
    let opts = FormatOptions {
        blocks: None,
        uuid: 0xF1,
        time: 0,
    };
    if sora_fs::format(&base, &opts).is_err() {
        gate::fail("FS powercut", "não formatou o volume sora-fs");
        return;
    }
    let base_image = base.image();
    let dev = LogDev {
        inner: MemDevice::from_image(base_image.clone()),
        log: RefCell::new(Vec::new()),
    };
    let Ok(mut fs) = Fs::mount(dev, MountOptions::default()) else {
        gate::fail("FS powercut", "não montou o volume sora-fs");
        return;
    };
    let mut states = vec![Snap::new()];
    for i in 0..10usize {
        let data = vec![i as u8; 1000 + 3000 * i];
        let name = alloc::format!("/f{i}");
        let ok = fs.write_file(&name, &data).is_ok()
            && (i % 3 != 2 || fs.remove(&alloc::format!("/f{}", i - 1)).is_ok())
            && fs.sync().is_ok();
        let Some(snap) = snapshot(&mut fs) else {
            gate::fail("FS powercut", "não listou o volume");
            return;
        };
        if !ok {
            gate::fail("FS powercut", "operação falhou no volume de teste");
            return;
        }
        states.push(snap);
    }
    let log = fs.into_device().log.into_inner();

    let (mut cuts, mut bad) = (0usize, 0usize);
    for cut in 0..=log.len() {
        let mut image = base_image.clone();
        for (lba, data) in &log[..cut] {
            let at = *lba as usize * 512;
            image[at..at + data.len()].copy_from_slice(data);
        }
        cuts += 1;
        let good = Fs::mount(MemDevice::from_image(image), MountOptions::default())
            .ok()
            .and_then(|mut fs| {
                let clean = fs.fsck().ok()?.is_clean();
                Some(clean && snapshot(&mut fs).is_some_and(|s| states.contains(&s)))
            })
            .unwrap_or(false);
        if !good {
            bad += 1;
        }
    }
    kprintln!("f1: {cuts} cortes de energia sobre {} gravações, {bad} inconsistentes", log.len());
    if bad == 0 && cuts > 20 {
        gate::pass("FS powercut");
    } else {
        gate::fail("FS powercut", "um corte de energia deixou o volume inconsistente");
    }
}

/// H1 (passo 1): tabela de handles com direitos.
pub fn h1() {
    use crate::handle::{self, Error, HandleTable, Kind, Object};

    let obj = |n| Object::blob(n).unwrap_or_else(|_| unreachable!());

    // Direitos: ler/gravar exigem o direito; fora do conjunto é recusado.
    let mut t = HandleTable::new();
    let rw = t.insert(obj(64), handle::READ | handle::WRITE).ok();
    let wo = t.insert(obj(64), handle::WRITE).ok();
    let ok = match (rw, wo) {
        (Some(rw), Some(wo)) => {
            t.write(rw, 4, b"abcd").is_ok()
                && t.read(rw, 4, 4).as_deref() == Ok(&b"abcd"[..])
                && t.read(wo, 0, 1) == Err(Error::Denied)
                && t.write(wo, 0, b"x").is_ok()
                && t.write(rw, 62, b"abcd") == Err(Error::Invalid)
                && t.read(rw, u64::MAX, 2) == Err(Error::Invalid)
                && t.info(rw) == Ok((handle::READ | handle::WRITE, Kind::Blob))
                && t.insert(obj(8), 0x100) == Err(Error::Invalid)
                && Object::blob(0).is_err()
                && Object::blob(handle::MAX_BLOB + 1).is_err()
        }
        _ => false,
    };
    if ok {
        gate::pass("HANDLE rights");
    } else {
        gate::fail("HANDLE rights", "direitos de leitura/gravação não são respeitados");
    }

    // Dup: só diminui, exige DUP, compartilha o objeto.
    let mut t = HandleTable::new();
    let a = t.insert(obj(16), handle::ALL).ok();
    let nodup = t.insert(obj(16), handle::READ | handle::WRITE).ok();
    let ok = match (a, nodup) {
        (Some(a), Some(nodup)) => {
            let ro = t.dup(a, handle::READ | handle::DUP).ok();
            let amplify = t.dup(a, handle::ALL).ok().and_then(|h| t.info(h).ok());
            let shared = ro.is_some_and(|ro| {
                t.write(a, 0, b"hi").is_ok() && t.read(ro, 0, 2).as_deref() == Ok(&b"hi"[..])
            });
            let narrowed = ro.is_some_and(|ro| {
                t.write(ro, 0, b"no") == Err(Error::Denied)
                    && t.dup(ro, handle::ALL).ok().and_then(|h| t.info(h).ok())
                        == Some((handle::READ | handle::DUP, Kind::Blob))
            });
            amplify.is_some()
                && shared
                && narrowed
                && t.dup(nodup, handle::READ) == Err(Error::Denied)
        }
        _ => false,
    };
    if ok {
        gate::pass("HANDLE dup");
    } else {
        gate::fail("HANDLE dup", "dup aumentou direitos, ignorou DUP ou não compartilhou o objeto");
    }

    // Close: o número deixa de valer, inclusive quando o espaço é reaproveitado; tabela cheia.
    let mut t = HandleTable::new();
    let h1 = t.insert(obj(8), handle::ALL).ok();
    let ok = h1.is_some_and(|h1| {
        let closed = t.close(h1).is_ok();
        let stale = t.read(h1, 0, 1) == Err(Error::BadHandle) && t.close(h1) == Err(Error::BadHandle);
        let reuse = t.insert(obj(8), handle::ALL).ok();
        let new_ok = reuse.is_some_and(|h2| h2 != h1 && t.read(h2, 0, 1).is_ok());
        let old_still_bad = t.read(h1, 0, 1) == Err(Error::BadHandle);
        let bogus = t.read(0, 0, 1) == Err(Error::BadHandle)
            && t.read(u64::MAX, 0, 1) == Err(Error::BadHandle)
            && t.read(9999, 0, 1) == Err(Error::BadHandle);
        let mut full = HandleTable::new();
        let mut last = Ok(0);
        for _ in 0..=handle::MAX_HANDLES {
            last = full.insert(obj(1), handle::READ);
        }
        closed && stale && new_ok && old_still_bad && bogus && last == Err(Error::Full)
    });
    if ok {
        gate::pass("HANDLE close");
    } else {
        gate::fail("HANDLE close", "handle fechado voltou a valer, ou a tabela não tem limite");
    }
}

/// H1 (passo 2): handles em ring 3 — `Blob` e arquivo da pasta pessoal pelas syscalls 44–51.
pub fn h1b() {
    use sora_host_common::Capability;

    use crate::process::{self, Exit, Image, Spawn, programs};

    let run = |name: &'static str, code: Vec<u8>, caps: Vec<Capability>| {
        let spawn = Spawn {
            caps,
            ..Spawn::default()
        };
        process::spawn_image(name, &Image::flat(&code), spawn)
            .ok()
            .and_then(|id| process::wait(id, 500))
            .map(|f| f.exit)
    };
    let _ = crate::fs::vfs::remove("/data/home/h1.txt");
    let full = run("ring3-handles", programs::handles(true), alloc::vec![Capability::Fs]);
    let file = crate::fs::vfs::read("/data/home/h1.txt").ok();
    let _ = crate::fs::vfs::remove("/data/home/h1.txt");
    if full == Some(Exit::Exited(0)) {
        gate::pass("HANDLE ring3");
    } else {
        kprintln!("handles ring3: {full:?}");
        gate::fail("HANDLE ring3", "o programa de handles em ring 3 falhou (código = passo)");
    }
    if file.as_deref() == Some(&b"abcd\0\0ab"[..]) {
        gate::pass("HANDLE file");
    } else {
        kprintln!("h1.txt: {file:?}");
        gate::fail("HANDLE file", "o arquivo gravado pelo handle não tem o conteúdo esperado");
    }
    let nocap = run("ring3-handles-nocap", programs::handles(false), Vec::new());
    if nocap == Some(Exit::Exited(0)) {
        gate::pass("HANDLE open cap");
    } else {
        kprintln!("handles nocap: {nocap:?}");
        gate::fail("HANDLE open cap", "handle_open funcionou sem a capability fs");
    }
}

/// G1 (memória compartilhada): um objeto `Shared` mapeado em dois processos ring 3 (um escreve, o
/// outro lê só leitura), direitos respeitados e nenhum frame vazado nem liberado em dobro.
pub fn g1_shared() {
    use crate::handle::{self, Object};
    use crate::process::{self, Exit, Image, Spawn, programs};

    let before = process::live_frames();
    let obj = match Object::shared(8192) {
        Ok(o) => o,
        Err(e) => {
            kprintln!("shared: {e:?}");
            gate::fail("SHARED map", "não criou o objeto de memória compartilhada");
            return;
        }
    };
    let spawn = |name: &'static str, code: Vec<u8>, rights: u32| {
        let opts = Spawn {
            paused: true,
            ..Spawn::default()
        };
        let id = process::spawn_image(name, &Image::flat(&code), opts).ok()?;
        process::insert_handle(id, obj.clone(), rights).ok()?;
        Some(id)
    };
    let writer = spawn(
        "ring3-shared-w",
        programs::shared_writer(),
        handle::READ | handle::WRITE,
    );
    let reader = spawn("ring3-shared-r", programs::shared_reader(), handle::READ);
    // Os dois nascem parados e só então rodam: um processo que acabasse antes do outro nascer
    // deixaria o `TaskId` ser reaproveitado pelo segundo.
    for id in [writer, reader].into_iter().flatten() {
        process::start(id);
    }
    // (o leitor espera o escritor girando em `yield`: prazo folgado para o TCG lento)
    let w = writer.and_then(|id| process::wait(id, 2000)).map(|f| f.exit);
    let r = reader.and_then(|id| process::wait(id, 2000)).map(|f| f.exit);
    let seen = obj.read(0, 4).ok();
    let seen2 = obj.read(4096, 4).ok();
    if w == Some(Exit::Exited(0))
        && r == Some(Exit::Exited(0))
        && seen.as_deref() == Some(&0x1122_3344u32.to_le_bytes()[..])
        && seen2.as_deref() == Some(&0x5566_7788u32.to_le_bytes()[..])
    {
        gate::pass("SHARED map");
    } else {
        kprintln!(
            "shared: escritor {w:?} ({writer:?}), leitor {r:?} ({reader:?}), kernel viu {seen:?} {seen2:?}"
        );
        gate::fail("SHARED map", "memória compartilhada entre processos não funcionou");
    }
    drop(obj);
    let after = process::live_frames();
    if after == before {
        gate::pass("SHARED frames");
    } else {
        kprintln!("shared: frames vivos {before} → {after}");
        gate::fail("SHARED frames", "frames vazados ou liberados em dobro");
    }
}

/// G1 (3b): objeto passado pelo IPC, framebuffer mapeado em ring 3 e entrada bruta para o processo
/// de exibição.
pub fn g1_display() {
    use sora_host_common::Capability;

    use crate::drivers::fb;
    use crate::process::{self, Exit, Image, Spawn, programs};

    let run = |name: &'static str, code: Vec<u8>, caps: Vec<Capability>, display: bool| {
        let spawn = Spawn {
            caps,
            display,
            ..Spawn::default()
        };
        process::spawn_image(name, &Image::flat(&code), spawn)
            .ok()
            .and_then(|id| process::wait(id, 1000))
            .map(|f| f.exit)
    };

    let before = process::live_frames();
    let obj = run(
        "ring3-ipc-object",
        programs::ipc_object(),
        alloc::vec![Capability::Ipc],
        false,
    );
    if obj == Some(Exit::Exited(0)) && process::live_frames() == before {
        gate::pass("IPC object");
    } else {
        kprintln!("ipc object: {obj:?}, frames {before} → {}", process::live_frames());
        gate::fail("IPC object", "objeto passado pelo canal falhou (código = passo) ou vazou frames");
    }

    let painted = run("ring3-fb", programs::fb_paint(), Vec::new(), true);
    // O pixel (0, 0) tem os bytes 40 80 FF 00 (o programa grava 0x00FF8040 direto na memória).
    let px = fb::raw().map(|(virt, _, _)| {
        // SAFETY: o framebuffer está mapeado no kernel e tem pelo menos um pixel.
        unsafe { core::ptr::read_volatile(virt as *const [u8; 4]) }
    });
    let denied = run("ring3-fb-denied", programs::fb_denied(), Vec::new(), false);
    if painted == Some(Exit::Exited(0))
        && px == Some([0x40, 0x80, 0xFF, 0x00])
        && denied == Some(Exit::Exited(0))
    {
        gate::pass("FB map");
    } else {
        kprintln!("fb map: {painted:?}, pixel {px:?}, sem permissão {denied:?}");
        gate::fail("FB map", "o processo de exibição não pintou o framebuffer, ou o acesso não foi negado");
    }

    // Entrada bruta: o processo assume a entrada; uma tecla e um movimento chegam a ele.
    let spawn = Spawn {
        caps: alloc::vec![Capability::Input],
        display: true,
        ..Spawn::default()
    };
    let id = process::spawn_image("ring3-sink", &Image::flat(&programs::input_sink()), spawn).ok();
    let mut grabbed = false;
    if let Some(id) = id {
        for _ in 0..300 {
            if crate::input::sink() == Some(id) {
                grabbed = true;
                break;
            }
            crate::sched::sleep_ticks(1);
        }
    }
    let key = grabbed
        && crate::input::route_key(sora_host_common::gfx::EventKind::KeyDown, 0x04);
    if grabbed {
        crate::input::inject_move(10, 20);
    }
    let exit = id.and_then(|id| process::wait(id, 1000)).map(|f| f.exit);
    let released = crate::input::sink() != id;
    crate::input::release();
    if key && exit == Some(Exit::Exited(0)) && released {
        gate::pass("INPUT grab");
    } else {
        kprintln!("input grab: pegou {grabbed}, tecla {key}, saída {exit:?}, devolveu {released}");
        gate::fail("INPUT grab", "o processo de exibição não recebeu a entrada bruta, ou ela não voltou ao kernel");
    }
}

/// G1 (degrau 3c): o compositor roda como processo de ring 3 (`compd`). O kernel manda uma janela
/// vermelha de 200×100, o compositor a desenha no framebuffer, um clique injetado no centro dela
/// volta como evento com coordenadas da janela, e depois a janela some e o compositor encerra.
pub fn g1_compd() {
    use crate::gui::{self, TEST_KEY_BASE};
    use crate::{compd, drivers::fb};

    const KEY: u32 = TEST_KEY_BASE + 7;

    const W: usize = 200;
    const H: usize = 100;
    let red = |buf: &[u8], info: &bootloader_api::info::FrameBufferInfo| -> (usize, (usize, usize, usize, usize)) {
        let bpp = info.bytes_per_pixel.max(1);
        let want: [u8; 3] = match info.pixel_format {
            bootloader_api::info::PixelFormat::Bgr => [0x00, 0x00, 0xFF],
            _ => [0xFF, 0x00, 0x00],
        };
        let (mut n, mut x0, mut y0, mut x1, mut y1) = (0, usize::MAX, usize::MAX, 0, 0);
        for y in 0..info.height {
            for x in 0..info.width {
                let o = y * info.stride * bpp + x * bpp;
                if buf.get(o..o + 3) == Some(&want[..]) {
                    n += 1;
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        (n, (x0, y0, x1, y1))
    };
    let scan = || {
        fb::raw().map(|(virt, len, info)| {
            // SAFETY: o framebuffer está mapeado no kernel com `len` bytes.
            let buf = unsafe { core::slice::from_raw_parts(virt as *const u8, len) };
            red(buf, &info)
        })
    };

    // O desktop padrão já é o `compd` (ligado por `gui::prepare`); o gate usa o mesmo.
    gui::prepare();
    let started = compd::active() && compd::running();
    let ready = compd::ready();
    compd::connect(KEY, "red");
    let pixels = alloc::vec![0xFFFF_0000u32; W * H];
    let created = compd::create_window(KEY, 1, W as u32, H as u32, "vermelha", false);
    compd::commit(KEY, 1, &pixels, Vec::new());

    // Espera a janela aparecer na tela.
    let mut seen = None;
    for _ in 0..300 {
        if let Some((n, bbox)) = scan()
            && n >= W * H * 9 / 10
        {
            seen = Some((n, bbox));
            break;
        }
        crate::sched::sleep_ticks(1);
    }

    // Clique no centro do conteúdo.
    let mut delivered = None;
    if let Some((_, (x0, y0, x1, y1))) = seen {
        let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
        crate::input::inject_move(cx, cy);
        crate::sched::sleep_ticks(5);
        crate::input::inject_button(1, true);
        crate::input::inject_button(1, false);
        for _ in 0..200 {
            for (key, window, kind, x, y) in gui::take_stray() {
                if (key, window, kind) == (KEY, 1, 3) {
                    delivered = Some((x, y, cx - x0, cy - y0));
                }
            }
            if delivered.is_some() {
                break;
            }
            crate::sched::sleep_ticks(1);
        }
    }

    compd::destroy_window(KEY, 1);
    compd::disconnect(KEY);
    let mut gone = false;
    for _ in 0..300 {
        if scan().is_some_and(|(n, _)| n < 50) {
            gone = true;
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    // O compositor continua vivo e com a entrada.
    let exited = compd::running();
    let released = crate::input::sink() == compd::task();

    let hit = delivered.is_some_and(|(x, y, ex, ey)| (x - ex as i32).abs() <= 2 && (y - ey as i32).abs() <= 2);
    kprintln!(
        "g1 compd: iniciou {started}, pronto {ready:?}, janela {created}, na tela {seen:?}, clique {delivered:?}, sumiu {gone}, segue vivo {exited}, entrada com ele {released}"
    );
    if started && ready.is_some() && created && seen.is_some() && hit && gone && exited && released {
        gate::pass("COMPD ring3");
    } else {
        gate::fail("COMPD ring3", "o compositor de ring 3 não desenhou a janela, não devolveu o clique ou perdeu a entrada");
    }
}

/// Conta os pixels de uma cor `(r, g, b)` no framebuffer; devolve a contagem e a caixa que os cerca.
fn fb_color(r: u8, g: u8, b: u8) -> Option<(usize, (usize, usize, usize, usize))> {
    use crate::drivers::fb;
    let (virt, len, info) = fb::raw()?;
    // SAFETY: o framebuffer está mapeado no kernel com `len` bytes.
    let buf = unsafe { core::slice::from_raw_parts(virt as *const u8, len) };
    let bpp = info.bytes_per_pixel.max(1);
    let want = match info.pixel_format {
        bootloader_api::info::PixelFormat::Bgr => [b, g, r],
        _ => [r, g, b],
    };
    let (mut n, mut x0, mut y0, mut x1, mut y1) = (0, usize::MAX, usize::MAX, 0, 0);
    for y in 0..info.height {
        for x in 0..info.width {
            let o = y * info.stride * bpp + x * bpp;
            if buf.get(o..o + 3) == Some(&want[..]) {
                n += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    Some((n, (x0, y0, x1, y1)))
}

/// G1 (fences kernel↔compositor): uma rajada de quadros numa janela sem esperar. Nunca mais de 2
/// buffers com o compositor, o quadro mais recente é o que fica na tela (os intermediários podem
/// ser descartados) e, quando tudo assenta, todos os buffers voltaram (release).
pub fn g1_fences() {
    use crate::{compd, gui::{self, TEST_KEY_BASE}};

    const KEY: u32 = TEST_KEY_BASE + 8;
    const W: usize = 160;
    const H: usize = 100;
    gui::prepare();
    compd::connect(KEY, "fences");
    let created = compd::create_window(KEY, 1, W as u32, H as u32, "fences", false);
    let colors = [(0xFFu8, 0u8, 0u8), (0, 0xFF, 0), (0, 0, 0xFF), (0xFF, 0xFF, 0), (0xFF, 0, 0xFF)];
    let mut max_in_flight = 0;
    for &(r, g, b) in &colors {
        let px = alloc::vec![0xFF00_0000u32 | (r as u32) << 16 | (g as u32) << 8 | b as u32; W * H];
        compd::commit(KEY, 1, &px, Vec::new());
        max_in_flight = max_in_flight.max(compd::in_flight(KEY, 1).unwrap_or(99));
    }
    // Espera a última cor (magenta) aparecer e os buffers voltarem.
    let mut last = 0;
    let mut settled = false;
    for _ in 0..400 {
        last = fb_color(0xFF, 0, 0xFF).map_or(0, |c| c.0);
        if last >= W * H * 9 / 10 && compd::quiescent() && compd::in_flight(KEY, 1) == Some(0) {
            settled = true;
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    let stale = fb_color(0xFF, 0, 0).map_or(0, |c| c.0).max(fb_color(0, 0xFF, 0).map_or(0, |c| c.0));
    compd::destroy_window(KEY, 1);
    compd::disconnect(KEY);
    kprintln!("g1 fences: criada {created}, máx. com o compositor {max_in_flight}, magenta {last}, vermelho/verde {stale}, assentou {settled}");
    if created && max_in_flight <= 2 && settled && stale < 100 {
        gate::pass("COMPD fences");
    } else {
        gate::fail("COMPD fences", "release/acquire entre o kernel e o compositor falhou (buffer reusado cedo, quadro final errado ou buffer não devolvido)");
    }
}

/// G1: o `compd` morre e o kernel volta a desenhar (`fallback_local`). Roda por último entre os
/// gates de GUI (depois dele o desktop é o do kernel).
pub fn g1_fallback() {
    use crate::{compd, gui, process};
    use sora_appvm::Status;
    use sora_host_common::gfx::{EventKind, InputEvent};

    const ID: u32 = 90;
    const W: usize = 120;
    const H: usize = 80;
    gui::prepare();
    if !gui::remote_mode() {
        gate::fail("COMPD fallback", "o compd não está ativo antes do teste");
        return;
    }
    let owner = crate::sched::current();
    let solid = |r: u8, g: u8, b: u8| -> Vec<u8> {
        [r, g, b, 0xFF].iter().copied().cycle().take(W * H * 4).collect()
    };
    gui::create(owner, ID, "fallback", "fallback", W as u32, H as u32);
    gui::present(owner, ID, &solid(0xFF, 0, 0xFF));
    let mut before = 0;
    for _ in 0..400 {
        before = fb_color(0xFF, 0, 0xFF).map_or(0, |c| c.0);
        if before >= W * H * 9 / 10 {
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    // App com swapchain mapeado: 30 quadros pelo compositor, depois espera uma tecla.
    let mapped_app = {
        use sora_host_common::Manifest;
        let manifest = Manifest::parse(
            "name = \"conf-a1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"gfx\", \"input\"]",
        )
        .expect("manifesto de teste válido");
        crate::fs::vfs::read("/sys/conformance/a1/swaploop.wasm")
            .ok()
            .and_then(|wasm| crate::apps::spawn(manifest, wasm, 4_000_000_000).ok())
    };
    let red0 = fb_color(0xFF, 0, 0).map_or(0, |c| c.0);
    let blue0 = fb_color(0, 0, 0xFF).map_or(0, |c| c.0);
    let mapped0 = gui::mapped_commits();
    let mut phase1 = false;
    for _ in 0..3000 {
        if gui::mapped_commits() >= mapped0 + 30 {
            phase1 = true;
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    // O último quadro da fase 1 é vermelho em BGRA (`[0, 0, 255, 255]`): a janela 64×64 mostra
    // vermelho na tela e nada de azul (pega troca de canais entre o app e o compositor).
    let mut red_new = 0;
    for _ in 0..200 {
        red_new = fb_color(0xFF, 0, 0).map_or(0, |c| c.0).saturating_sub(red0);
        if red_new >= 64 * 64 * 9 / 10 {
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    let blue_new = fb_color(0, 0, 0xFF).map_or(0, |c| c.0).saturating_sub(blue0);
    // Mata o compositor (sem o `Quit` educado) e espera o kernel assumir.
    let killed = compd::task().is_some_and(process::kill);
    let mut took_over = false;
    for _ in 0..600 {
        gui::poll_compositor();
        if !gui::remote_mode() {
            took_over = true;
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    // O motor do kernel desenha o que o app mandar agora.
    gui::present(owner, ID, &solid(0, 0xFF, 0));
    let mut after = 0;
    for _ in 0..400 {
        gui::poll_compositor();
        after = fb_color(0, 0xFF, 0).map_or(0, |c| c.0);
        if after >= W * H * 9 / 10 {
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    gui::destroy(owner, ID);
    // Acorda o app mapeado: a fase 2 roda com o kernel desenhando.
    let key = InputEvent { kind: EventKind::KeyDown, surface: 1, code: 1, x: 0, y: 0 };
    let sent = mapped_app
        .and_then(crate::apps::task_of)
        .is_some_and(|t| process::push_event(t, key));
    let mapped_done = mapped_app.and_then(|j| crate::apps::wait(j, 6000));
    let mapped_frames = gui::mapped_commits() - mapped0;
    let mapped_ok = mapped_done.as_ref().is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && f.frames.first().is_some_and(|fr| fr.presents == 60 && fr.pixels[..4] == [0, 255, 0, 255])
    });
    kprintln!(
        "g1 fallback mapeado: fase1 {phase1}, vermelho +{red_new}, azul +{blue_new}, tecla {sent}, quadros pelo compd {mapped_frames}, ok {mapped_ok}"
    );
    if phase1 && red_new >= 64 * 64 * 9 / 10 && blue_new < 100 && sent && mapped_frames == 30 && mapped_ok {
        gate::pass("COMPD fallback mapped");
    } else {
        gate::fail("COMPD fallback mapped", "o swapchain mapeado não sobreviveu à morte do compd");
    }
    kprintln!("g1 fallback: magenta antes {before}, matou {killed}, kernel assumiu {took_over}, verde depois {after}");
    if before >= W * H * 9 / 10 && killed && took_over && after >= W * H * 9 / 10 {
        gate::pass("COMPD fallback");
    } else {
        gate::fail("COMPD fallback", "o kernel não voltou a desenhar depois que o compd morreu");
    }
}

/// H1 (passo 2b): conformance de `sora:app/handle` em ring 3 (mesmas expectativas da Linux Edition).
pub fn conf_h1() {
    use sora_appvm::Status;
    use crate::apps;
    use sora_host_common::Manifest;

    use crate::fs::vfs;

    let run_file = |file: &str, caps: &str| {
        let manifest = Manifest::parse(&alloc::format!(
            "name = \"conf-h1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido");
        let wasm = vfs::read(&alloc::format!("/sys/conformance/h1/{file}.wasm")).ok()?;
        let job = apps::spawn_opts(manifest, wasm, 20_000_000, apps::Opts::default()).ok()?;
        apps::wait(job, 3000)
    };
    let run = |caps: &str| run_file("handle", caps);
    let logs = |f: &apps::Finished| {
        f.result
            .as_ref()
            .map(|r| r.logs.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let full = run("\"log\", \"fs\"").is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && logs(&f)
                == [
                    "sem o direito de gravação",
                    "handle inválido",
                    "caminho inválido: Grande?TXT",
                    "direitos inválidos",
                    "handle ok",
                ]
    });
    let nocap = run("\"log\"").is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::CapabilityDenied("fs"))
    });
    kprintln!("conf h1: handle → {full}, sem capability → {nocap}");
    if full && nocap {
        gate::pass("CONF h1");
    } else {
        gate::fail("CONF h1", "a conformance de handles divergiu da Linux Edition");
    }

    // Passo 3: handles pelo IPC, com direitos reduzidos (mesmas expectativas da Linux Edition).
    let pass = run_file("transfer", "\"log\", \"fs\", \"ipc\"").is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && logs(&f)
                == [
                    "sem o direito de transferir",
                    "direitos inválidos",
                    "a próxima mensagem é um handle: use recv-handle",
                    "sem o direito de gravação",
                    "a próxima mensagem não é um handle: use recv",
                    "transfer ok",
                ]
    });
    let nocap = run_file("transfer", "\"log\", \"fs\"").is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::CapabilityDenied("ipc"))
    });
    kprintln!("conf h1b: transfer → {pass}, sem ipc → {nocap}");
    if pass && nocap {
        gate::pass("CONF h1b");
    } else {
        gate::fail("CONF h1b", "a passagem de handles divergiu da Linux Edition");
    }

    // Dois processos de verdade: o pai passa só a leitura ao filho (`xferchild`) pelo IPC.
    let two = run_file("xfer_parent", "\"log\", \"fs\", \"ipc\", \"proc\"").is_some_and(|f| {
        let ok = f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && logs(&f) == ["filho leu e não gravou", "transfer 2p ok"];
        if !ok {
            kprintln!("conf h1c: {:?}", f.result);
        }
        ok
    });
    if two {
        gate::pass("CONF h1c");
    } else {
        gate::fail("CONF h1c", "a passagem de handles entre dois processos falhou");
    }

    // V1: dois apps reais feitos com o SDK (`h1e2e` + `h1peer`, em /sys/apps), ponta a ponta.
    let e2e = apps::load("/sys/apps/h1e2e")
        .ok()
        .and_then(|(m, w)| {
            let job = apps::spawn_opts(m, w, 50_000_000, apps::Opts::default()).ok()?;
            apps::wait(job, 6000)
        })
        .is_some_and(|f| {
            let ok = f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && logs(&f) == ["e2e h1 ok"];
            if !ok {
                kprintln!("conf h1e: {:?}", f.result);
            }
            ok
        });
    if e2e {
        gate::pass("CONF h1e");
    } else {
        gate::fail("CONF h1e", "o teste ponta a ponta com apps do SDK falhou");
    }

    // Passo 4: superfícies emprestadas com direitos (só no Core): o filho presenta, não passa
    // adiante sem `transfer`, e só destrói a janela que veio com `destroy`.
    let surf = run_file("surf_parent", "\"log\", \"gfx\", \"ipc\", \"proc\", \"wm\"").is_some_and(|f| {
        let ok = f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && logs(&f) == ["direitos inválidos", "superfícies ok"];
        if !ok {
            kprintln!("conf h1d: {:?}", f.result);
        }
        ok
    });
    if surf {
        gate::pass("CONF h1d");
    } else {
        gate::fail("CONF h1d", "as superfícies emprestadas entre dois processos falharam");
    }
}

/// G1: o motor de janelas do vibeOS (`sora-wm`, via `sora-compositor`) roda dentro do kernel:
/// uma janela de 200×100 vermelha é desenhada com moldura sobre o papel de parede, numa tela de
/// memória (sem SSE, no heap do kernel).
pub fn g1() {
    use sora_compositor::{Compositor, Config};
    let t0 = crate::arch::apic::ticks();
    let ok = (|| {
        let mut c = Compositor::new(Config { dark: true, ..Config::default() }, 640, 400)?;
        let a = c.connect(0, "g1")?;
        c.create_window(0, a, 1, "g1", 200, 100);
        if !c.commit(0, a, 1, 200, 100, &alloc::vec![0xffff_0000u32; 200 * 100]) {
            return None;
        }
        let mut px = alloc::vec![0u32; 640 * 400];
        for t in 1..=20u64 {
            c.engine.tick(t * 50);
            c.render(t * 50, &mut px, 640, 400);
        }
        let red = px.iter().filter(|&&p| p == 0xffff_0000).count();
        let painted = px.iter().filter(|&&p| p != 0).count();
        kprintln!("g1: {red} px do app, {painted} px pintados, {} janela(s)", c.engine.windows().len());
        (red >= 200 * 100 - 400 && painted > 640 * 300 && c.engine.windows().len() == 1).then_some(())
    })()
    .is_some();
    kprintln!("g1: {} ms", (crate::arch::apic::ticks() - t0) * crate::arch::apic::TICK_MS);
    if ok {
        gate::pass("GUI sora-wm");
    } else {
        gate::fail("GUI sora-wm", "o sora-wm não desenhou a janela dentro do kernel");
    }
}

/// Eventos de teclado (layout US) para digitar `text` numa janela: `\n` = Enter, `\x08` = Backspace.
fn typed(text: &str) -> Vec<sora_host_common::gfx::InputEvent> {
    use sora_host_common::gfx::{EventKind, InputEvent};
    let mut out = Vec::new();
    let mut key = |code: u32, shift: bool| {
        let ev = |kind, code| InputEvent { kind, surface: 1, code, x: 0, y: 0 };
        if shift {
            out.push(ev(EventKind::KeyDown, 0xE1));
        }
        out.push(ev(EventKind::KeyDown, code));
        out.push(ev(EventKind::KeyUp, code));
        if shift {
            out.push(ev(EventKind::KeyUp, 0xE1));
        }
    };
    for c in text.chars() {
        match c {
            'a'..='z' => key(0x04 + (c as u32 - 'a' as u32), false),
            'A'..='Z' => key(0x04 + (c as u32 - 'A' as u32), true),
            '1'..='9' => key(0x1E + (c as u32 - '1' as u32), false),
            '0' => key(0x27, false),
            '!' => key(0x1E, true),
            '(' => key(0x26, true),
            ')' => key(0x27, true),
            '%' => key(0x22, true),
            '^' => key(0x23, true),
            '*' => key(0x25, true),
            '+' => key(0x2E, true),
            '=' => key(0x2E, false),
            '-' => key(0x2D, false),
            '.' => key(0x37, false),
            ':' => key(0x33, true),
            '/' => key(0x38, false),
            ' ' => key(0x2C, false),
            ';' => key(0x33, false),
            '\'' => key(0x34, false),
            '|' => key(0x31, true),
            '\n' => key(0x28, false),
            '\x08' => key(0x2A, false),
            _ => {}
        }
    }
    out
}

/// Executa um app da sysimg (`/sys/apps/<name>`) com `events` + fechar a janela no fim.
fn run_app_events(
    name: &str,
    mut events: Vec<sora_host_common::gfx::InputEvent>,
) -> Option<crate::apps::Finished> {
    use sora_host_common::gfx::{EventKind, InputEvent};
    events.push(InputEvent { kind: EventKind::Close, surface: 1, code: 0, x: 0, y: 0 });
    let (m, w) = crate::apps::load(&alloc::format!("/sys/apps/{name}")).ok()?;
    let job = crate::apps::spawn_with_events(m, w, 3_000_000_000, events).ok()?;
    crate::apps::wait(job, 6000)
}

/// Linhas de log do app, na ordem.
fn app_logs(f: &crate::apps::Finished) -> Vec<alloc::string::String> {
    f.result
        .as_ref()
        .ok()
        .map(|r| r.logs.iter().map(|(_, m)| m.clone()).collect())
        .unwrap_or_default()
}

/// Quadro final com tamanho `(w, h)` e pelo menos `min_colors` cores diferentes (janela de verdade,
/// não um retângulo liso).
fn frame_looks_drawn(f: &crate::apps::Finished, w: u32, h: u32, min_colors: usize) -> bool {
    let Some(fr) = f.frames.first() else { return false };
    if (fr.width, fr.height) != (w, h) {
        return false;
    }
    let mut seen: Vec<[u8; 4]> = Vec::new();
    for p in fr.pixels.chunks_exact(4) {
        let c = [p[0], p[1], p[2], p[3]];
        if !seen.contains(&c) {
            seen.push(c);
            if seen.len() >= min_colors {
                return true;
            }
        }
    }
    false
}

/// Gate `CLI text` (U1): os utilitários de texto reais, em ring 3, com as mesmas expectativas de
/// `libs/appvm/tests/conformance_u1.rs`.
pub fn u1() {
    use alloc::string::String;

    use sora_appvm::Status;

    use crate::apps;

    let run = |name: &str, args: &[&str], lines: &[&str]| {
        let (m, w) = apps::load(&alloc::format!("/sys/apps/{name}")).ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(lines.iter().map(|s| String::from(*s)).collect()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 200_000_000, opts).ok()?, 3000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let out = |name: &str, args: &[&str], lines: &[&str], want: &str| {
        run(name, args, lines).is_some_and(|(s, o)| s == Status::Ok && o == want)
    };
    let cases = [
        ("true", run("true", &[], &[]).is_some_and(|(s, _)| s == Status::Ok)),
        (
            "false",
            run("false", &[], &[])
                .is_some_and(|(s, _)| s == Status::AppError("o app saiu com código 1".into())),
        ),
        ("head", out("head", &["-n", "2"], &["1", "2", "3"], "1\n2\n")),
        ("tail", out("tail", &["-n", "2"], &["1", "2", "3"], "2\n3\n")),
        ("wc", out("wc", &[], &["um dois", "tres"], " 2  3 13\n")),
        ("cut", out("cut", &["-d:", "-f2"], &["a:b:c", "d:e:f"], "b\ne\n")),
        ("tr", out("tr", &["a-z", "A-Z"], &["ola"], "OLA\n")),
        ("sort", out("sort", &["-u"], &["b", "a", "b"], "a\nb\n")),
        ("sort -nr", out("sort", &["-nr"], &["9", "10", "100"], "100\n10\n9\n")),
        ("uniq", out("uniq", &["-c"], &["a", "a", "b"], "      2 a\n      1 b\n")),
        ("cksum", out("cksum", &[], &["123456789"], "1552147931 10\n")),
        ("grep", out("grep", &["-n", "gato"], &["um gato", "dois cães", "gatos"], "1:um gato\n3:gatos\n")),
        ("grep -o", out("grep", &["-o", "[0-9]+"], &["a 12 b 345"], "12\n345\n")),
        (
            "grep sem casamento",
            run("grep", &["zebra"], &["gato"])
                .is_some_and(|(s, _)| s == Status::AppError("o app saiu com código 1".into())),
        ),
    ];
    let mut ok = true;
    for (name, passed) in cases {
        kprintln!("cli text: {name} → {}", if passed { "ok" } else { "DIVERGIU" });
        ok &= passed;
    }
    if ok {
        gate::pass("CLI text");
    } else {
        gate::fail("CLI text", "algum utilitário de texto divergiu da Linux Edition");
    }

    // `date` (I3): lê o relógio e as preferências de fuso e idioma do sistema.
    let want_date = |zone: &str, lang: &str, args: &[&str], want: &str| {
        let _ = crate::settings::set("utc-offset", zone);
        let _ = crate::settings::set("language", lang);
        out("date", args, &[], want)
    };
    let year = run("date", &["-u", "+%Y"], &[]).and_then(|(_, o)| o.trim().parse::<u32>().ok());
    let date_ok = [
        ("fuso -03:00", want_date("-180", "pt-BR", &["+%z"], "-0300\n")),
        ("fuso +05:30", want_date("330", "en", &["+%z"], "+0530\n")),
        ("-u ignora o fuso", want_date("330", "en", &["-u", "+%z %Z"], "+0000 UTC\n")),
        ("formato %%", want_date("0", "pt-BR", &["+100%%"], "100%\n")),
        ("argumento inválido", run("date", &["x"], &[]).is_some_and(|(s, _)| s == Status::AppError("o app saiu com código 2".into()))),
        ("relógio real", year.is_some_and(|y| (2026..2100).contains(&y))),
    ];
    let _ = crate::settings::set("utc-offset", "0");
    let _ = crate::settings::set("language", "pt-BR");
    let mut ok = true;
    for (name, passed) in date_ok {
        kprintln!("cli date: {name} → {}", if passed { "ok" } else { "DIVERGIU" });
        ok &= passed;
    }
    if ok {
        gate::pass("CLI date");
    } else {
        gate::fail("CLI date", "o date não respeitou o fuso, o idioma ou o relógio");
    }
}

/// Gate `ABI table` (ADR-043): a tabela de `sora-abi` (fonte única dos números de syscall, dos
/// erros e dos limites) está inteira e bate com o que o kernel de fato impõe.
pub fn abi() {
    use sora_abi::{limits, rights, syscall};

    let table = syscall::ALL.iter().enumerate().all(|(i, (n, _))| *n == i as u64)
        && syscall::name(syscall::SYS_POWER_OFF) == Some("power_off")
        && syscall::name(syscall::ALL.len() as u64).is_none();
    let kernel = limits::MAX_HANDLES == crate::handle::MAX_HANDLES
        && limits::MAX_BLOB == crate::handle::MAX_BLOB
        && limits::MAX_SHARED == crate::handle::MAX_SHARED
        && rights::READ == crate::handle::READ
        && rights::WRITE == crate::handle::WRITE
        && rights::DUP == crate::handle::DUP
        && rights::TRANSFER == crate::handle::TRANSFER
        && rights::ALL == crate::handle::ALL;
    kprintln!("abi → tabela {} kernel {}", if table { "ok" } else { "DIVERGIU" }, if kernel { "ok" } else { "DIVERGIU" });
    if table && kernel {
        gate::pass("ABI table");
    } else {
        gate::fail("ABI table", "a tabela de sora-abi não bate com a do kernel");
    }
}

/// Gates `SH pipe` e `SH script` (U1): o `sh` real, em ring 3, ligando programas por pipes
/// (`proc.spawn-io`) e rodando um roteiro com laços, funções e `$(...)`.
pub fn sh() {
    use alloc::string::String;

    use sora_appvm::Status;

    use crate::apps;

    let run = |script: &str| {
        let (m, w) = apps::load("/sys/apps/sh").ok()?;
        let opts = apps::Opts {
            args: alloc::vec![String::from("-c"), String::from(script)],
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 400_000_000, opts).ok()?, 10_000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let pipe = run(
        "echo banana > lista.txt; echo maca >> lista.txt; echo banana >> lista.txt; echo uva >> lista.txt; \
         echo banana >> lista.txt; sort lista.txt | uniq -c | sort -nr | head -n 1; \
         grep -c a lista.txt; tr a-z A-Z < lista.txt | head -n 2; \
         cat lista.txt | wc -l; echo oi | cat | hexdump; rm lista.txt",
    );
    let pipe_ok = pipe.is_some_and(|(s, o)| {
        s == Status::Ok && o == "      3 banana\n5\nBANANA\nMACA\n5\n00000000  6f 69 0a                                        |oi.|\n"
    });
    kprintln!("sh pipe → {}", if pipe_ok { "ok" } else { "DIVERGIU" });
    if pipe_ok {
        gate::pass("SH pipe");
    } else {
        gate::fail("SH pipe", "o pipeline do sh divergiu da Linux Edition");
    }

    let script = run(
        "dobra() { echo $1$1; }; \
         for w in a b c; do dobra $w; done; \
         n=a; while [ $n != aaa ]; do n=${n}a; done; echo $n; \
         x=$(dobra z); echo \"[$x]\"; \
         case $x in zz) echo caso;; *) echo outro;; esac; \
         if grep -q nada /sys/nada 2>/dev/null; then echo sim; else echo status=$?; fi; exit 3",
    );
    let script_ok = script.is_some_and(|(s, o)| {
        s == Status::AppError("o app saiu com código 3".into())
            && o == "aa\nbb\ncc\naaa\n[zz]\ncaso\nstatus=2\n"
    });
    kprintln!("sh script → {}", if script_ok { "ok" } else { "DIVERGIU" });
    if script_ok {
        gate::pass("SH script");
    } else {
        gate::fail("SH script", "o roteiro do sh divergiu da Linux Edition");
    }

    // cwd por processo, herdado pelos programas que o sh inicia (ADR-029).
    let cd = run(
        "mkdir cwdg; cd cwdg; pwd; echo oi > a.txt; ls; cat a.txt; cd ..; pwd; cat cwdg/a.txt; \
         rm cwdg/a.txt; rm cwdg",
    );
    let cd_ok = cd.is_some_and(|(s, o)| {
        s == Status::Ok && o == "/cwdg\na.txt                 3\noi\n/\noi\n"
    });
    kprintln!("sh cd → {}", if cd_ok { "ok" } else { "DIVERGIU" });
    if cd_ok {
        gate::pass("SH cd");
    } else {
        gate::fail("SH cd", "o cwd herdado do sh divergiu da Linux Edition");
    }

    // Comandos pequenos embutidos no sh (seq, printf, basename, dirname, tee, touch, cp, mv,
    // rmdir, sleep, mktemp): arquivos de verdade pelo VFS do kernel.
    let tools = run(
        "(seq 3; printf '%s-%03d\\n' a 7; basename /x/y.txt .txt; dirname /x/y.txt; \
         echo hi | tee t1 >/dev/null; touch t2; cp t1 t3; mv t3 t4; cat t4; mkdir d9; rmdir d9; \
         sleep 0; f=$(mktemp); cat $f; rm $f t1 t2 t4; echo fim) 2>&1",
    );
    let tools_ok = tools.as_ref().is_some_and(|(s, o)| {
        *s == Status::Ok && o == "1\n2\n3\na-007\ny\n/x\nhi\nfim\n"
    });
    kprintln!("sh tools → {} {:?}", if tools_ok { "ok" } else { "DIVERGIU" }, tools);
    if tools_ok {
        gate::pass("SH tools");
    } else {
        gate::fail("SH tools", "os comandos embutidos do sh (seq, printf, cp, mv, tee, ...) divergiram do esperado");
    }

    // ps, mem, uptime (apps com a capability `sysinfo`) e uname (embutido): só a estrutura, os
    // valores mudam a cada boot.
    let sys = run("uname -s; uname -m; ps | grep -c NOME; mem | grep -c Mem:; uptime | grep -c 'ligado há'");
    let sys_ok = sys.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o == "SORAOS\nx86_64\n1\n1\n1\n");
    kprintln!("sh sys → {} {:?}", if sys_ok { "ok" } else { "DIVERGIU" }, sys);
    if sys_ok {
        gate::pass("SH sys");
    } else {
        gate::fail("SH sys", "ps/mem/uptime/uname não mostraram o esperado");
    }

    // Aritmética `$((..))` e heredocs (`<<`, `<<-`, `<<'FIM'`) no sh.
    let expand = run(
        "n=4; echo $((n*n+1)) $((7 % 3)); i=0; while [ $i -lt 3 ]; do i=$((i+1)); done; echo $i\n\
         cat <<FIM\nn=$n dobro=$((n*2))\nFIM\n\
         cat <<-'FIM'\n\t$n cru\n\tFIM\n\
         cat <<A | tr a-z A-Z\npipe\nA\n",
    );
    let expand_ok = expand.as_ref().is_some_and(|(s, o)| {
        *s == Status::Ok && o == "17 1\n3\nn=4 dobro=8\n$n cru\nPIPE\n"
    });
    kprintln!("sh expand → {} {:?}", if expand_ok { "ok" } else { "DIVERGIU" }, expand);
    if expand_ok {
        gate::pass("SH expand");
    } else {
        gate::fail("SH expand", "$((..)) ou heredoc do sh divergiu do esperado");
    }

    // `poweroff` (capability `power`, ADR-042): o app pede e o kernel recebe o pedido de
    // desligamento (contado em modo de teste, sem desligar, para não encerrar o QEMU); o `sh`, sem a
    // capability, não pode pedir (ele só roda o app).
    crate::gui::set_power_dry_run(true);
    let before = crate::gui::power_requests();
    let off = run("poweroff");
    let asked = crate::gui::power_requests() == before + 1;
    crate::gui::set_power_dry_run(false);
    let off_ok = off.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o.contains("desligando")) && asked;
    kprintln!("sh poweroff → {} {:?} pedido={asked}", if off_ok { "ok" } else { "DIVERGIU" }, off);
    if off_ok {
        gate::pass("POWER off");
    } else {
        gate::fail("POWER off", "o app poweroff não chegou ao kernel como um pedido de desligamento");
    }
}

/// Gates `CLI sed` e `CLI diff-patch` (U2): `sed`, `diff` e `patch` reais, em ring 3, com as mesmas
/// expectativas de `libs/appvm/tests/conformance_u1.rs` e da Linux Edition.
pub fn u2() {
    use alloc::string::String;

    use sora_appvm::Status;

    use crate::apps;

    let tool = |name: &str, args: &[&str], lines: &[&str]| {
        let (m, w) = apps::load(&alloc::format!("/sys/apps/{name}")).ok()?;
        let opts = apps::Opts {
            args: args.iter().map(|s| String::from(*s)).collect(),
            term_input: Some(lines.iter().map(|s| String::from(*s)).collect()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 200_000_000, opts).ok()?, 3000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let out = |name: &str, args: &[&str], lines: &[&str], want: &str| {
        tool(name, args, lines).is_some_and(|(s, o)| s == Status::Ok && o == want)
    };
    let cases = [
        ("s///g", out("sed", &["s/a/X/g"], &["banana"], "bXnXnX\n")),
        ("grupos", out("sed", &["s/\\(an\\)/[\\1]/g"], &["banana"], "b[an][an]a\n")),
        ("ERE e &", out("sed", &["-E", "s/[0-9]+/<&>/g"], &["a12b345"], "a<12>b<345>\n")),
        ("-n endereço", out("sed", &["-n", "2,3p"], &["1", "2", "3", "4"], "2\n3\n")),
        ("d e $", out("sed", &["2d;$d"], &["1", "2", "3", "4"], "1\n3\n")),
        ("y e q", out("sed", &["-e", "y/abc/xyz/", "-e", "2q"], &["abc", "cab", "bca"], "xyz\nzxy\n")),
        (
            "erro de sintaxe",
            tool("sed", &["s/a/b"], &["x"]).is_some_and(|(s, _)| s == Status::AppError("o app saiu com código 1".into())),
        ),
    ];
    let mut ok = true;
    for (name, passed) in cases {
        kprintln!("cli sed: {name} → {}", if passed { "ok" } else { "DIVERGIU" });
        ok &= passed;
    }
    if ok {
        gate::pass("CLI sed");
    } else {
        gate::fail("CLI sed", "o sed divergiu da Linux Edition");
    }

    // diff → patch pelo sh: gera o diff, aplica, confere que não há mais diferença e desfaz com -R.
    let run = |script: &str| {
        let (m, w) = apps::load("/sys/apps/sh").ok()?;
        let opts = apps::Opts {
            args: alloc::vec![String::from("-c"), String::from(script)],
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 400_000_000, opts).ok()?, 10_000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let dp = run(
        "echo um > pa; echo dois >> pa; echo tres >> pa; echo um > pb; echo DOIS >> pb; echo tres >> pb; \
         diff pa pb > pd.diff; echo rc=$?; patch pa < pd.diff; diff pa pb; echo rc=$?; cat pa; \
         patch -R pa < pd.diff; cat pa; echo rc=$?; \
         echo x > pa; patch pa < pd.diff; echo rc=$?; cat pa; rm pa pb pd.diff",
    );
    let dp_ok = dp.is_some_and(|(s, o)| {
        s == Status::Ok
            && o == "rc=1\naplicado: pa\nrc=0\num\nDOIS\ntres\naplicado: pa\num\ndois\ntres\nrc=0\n\
                     patch: pa: bloco #1 não casa (perto da linha 1)\npatch: nada foi alterado\nrc=1\nx\n"
    });
    kprintln!("diff-patch → {}", if dp_ok { "ok" } else { "DIVERGIU" });
    if dp_ok {
        gate::pass("CLI diff-patch");
    } else {
        gate::fail("CLI diff-patch", "diff/patch divergiram da Linux Edition");
    }
}

/// Gates `ARC gzip`, `ARC tar`, `ARC unzip` e `ARC unsafe` (U3): `gzip`, `tar` e `unzip` reais, em
/// ring 3, pelo `sh`, com as mesmas expectativas de `conformance_u1.rs`. A extração passa pelo
/// `rename` do `sora:app/sysinfo` (arquivo temporário + troca de nome).
pub fn u3() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::fs::Fs;

    use crate::apps;

    let mut hfs = crate::fs::home::HomeFs;
    let _ = hfs.write("z.zip", include_bytes!("../../libs/archive/tests/py.zip"));
    let _ = hfs.write("unsafe.tar", include_bytes!("../../libs/archive/tests/unsafe.tar"));
    let run = |script: &str| {
        let (m, w) = apps::load("/sys/apps/sh").ok()?;
        let opts = apps::Opts {
            args: alloc::vec![String::from("-c"), String::from(script)],
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let f = apps::wait(apps::spawn_opts(m, w, 600_000_000, opts).ok()?, 20_000)?;
        let st = f.result.ok()?.status;
        Some((st, f.term_output))
    };
    let check = |gate_name: &'static str, script: &str, want: &str, why: &'static str| {
        let r = run(script);
        let passed = r.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o == want);
        kprintln!("{gate_name} → {}", if passed { "ok" } else { "DIVERGIU" });
        if !passed {
            kprintln!("{gate_name}: obtido {:?}", r.map(|(s, o)| (s, o)));
        }
        if passed {
            gate::pass(gate_name);
        } else {
            gate::fail(gate_name, why);
        }
    };
    check(
        "ARC gzip",
        "echo ola mundo > ga; gzip -k ga; zcat ga.gz; rm ga; gunzip ga.gz; cat ga; echo xyz | gzip | gunzip; rm ga",
        "ola mundo\nola mundo\nxyz\n",
        "o gzip divergiu da Linux Edition",
    );
    check(
        "ARC tar",
        "mkdir td; echo um > td/a; echo dois > td/b; tar -czf t.tgz td; tar -tf t.tgz; rm td/a; rm td/b; rm td; \\
         tar -xf t.tgz; cat td/a; cat td/b; rm td/a; rm td/b; rm td; rm t.tgz",
        "td/\ntd/a\ntd/b\num\ndois\n",
        "o tar divergiu da Linux Edition",
    );
    check(
        "ARC unzip",
        "unzip -q -d zd z.zip; cat zd/ola.txt; unzip -p z.zip sub/rep.txt | grep -c repete; \\
         rm zd/ola.txt; rm zd/sub/rep.txt; rm zd/sub; rm zd; rm z.zip",
        "ola mundo\n1\n",
        "o unzip divergiu da Linux Edition",
    );
    check(
        "ARC unsafe",
        "tar -xf unsafe.tar; echo rc=$?; cat ok.txt; cat evil.txt; cat abs.txt; cat lnk; rm ok.txt; rm unsafe.tar",
        "tar: '../evil.txt': componente '..' no caminho; entrada ignorada\n\
         tar: '/abs.txt': caminho absoluto; entrada ignorada\n\
         tar: 'lnk': link ou arquivo especial não é extraído; entrada ignorada\n\
         rc=2\nseguro\n\
         cat: não existe: evil.txt\ncat: não existe: abs.txt\ncat: não existe: lnk\n",
        "o tar extraiu algo inseguro ou deixou de recusar",
    );
}

/// Conformance U0 (fluxos padrão, ADR-028) em ring 3, com as mesmas expectativas da Linux Edition.
pub fn u0() {
    use alloc::string::String;

    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    let run = |caps: &str, lines: Vec<&str>| {
        let manifest = Manifest::parse(&alloc::format!(
            "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .expect("manifesto de teste válido");
        let wasm = vfs::read("/sys/conformance/u0/stdio.wasm").ok()?;
        let opts = apps::Opts {
            term_input: Some(lines.into_iter().map(String::from).collect()),
            ..apps::Opts::default()
        };
        let job = apps::spawn_opts(manifest, wasm, 20_000_000, opts).ok()?;
        apps::wait(job, 3000)
    };
    let status = |f: &apps::Finished| f.result.as_ref().ok().map(|r| r.status.clone());
    let cases = [
        (
            "entrada até closed",
            run("\"term\"", alloc::vec!["abc", "de"]).is_some_and(|f| {
                status(&f) == Some(Status::Ok) && f.term_output == "ola\nfalha\nabc\nde\nfim\n"
            }),
        ),
        (
            "sem entrada",
            run("\"term\"", Vec::new())
                .is_some_and(|f| status(&f) == Some(Status::Ok) && f.term_output == "ola\nfalha\nfim\n"),
        ),
        (
            "sem capability",
            run("\"log\"", Vec::new()).is_some_and(|f| status(&f) == Some(Status::CapabilityDenied("term"))),
        ),
    ];
    // `proc.wait-code`: o pai confere 0, 3 e 1 dos filhos `conf-*`.
    let exit_codes = (|| {
        let wasm = vfs::read("/sys/conformance/u0/exitcode.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"proc\"]",
        )
        .ok()?;
        let r = apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?.result.ok()?;
        let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
        Some(r.status == Status::Ok && logs == ["ok0=0", "exit3=3", "falha=1"])
    })()
    .unwrap_or(false);
    // `proc.spawn-io`: o pai liga entrada, saída e erro de `conf-stdio` a canais (pipe).
    let pipe = (|| {
        let wasm = vfs::read("/sys/conformance/u0/pipe.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"proc\", \"ipc\"]",
        )
        .ok()?;
        let f = apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?;
        let r = f.result.ok()?;
        let logs: Vec<&str> = r.logs.iter().map(|(_, m)| m.as_str()).collect();
        Some(
            r.status == Status::Ok
                && logs == ["stdout=ola\nabc\nde\nfim\n", "stderr=falha\n", "codigo=0"]
                && f.term_output.is_empty(),
        )
    })()
    .unwrap_or(false);
    // `wasi:filesystem` sobre a pasta pessoal (`/data/home`), com e sem a capability `fs`.
    let files = |caps: &str| {
        let wasm = vfs::read("/sys/conformance/u0/files.wasm").ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-u0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 3000)?.result.ok()
    };
    let files_ok = files("\"log\", \"fs\"").is_some_and(|r| {
        r.status == Status::Ok
            // `mtime=0`: o volume de dados pode não guardar a hora (FAT).
            && r.logs.iter().map(|(_, m)| if m == "mtime=0" { "mtime=1" } else { m.as_str() }).collect::<Vec<_>>()
                == [
                    "preopen=/data/home",
                    "arquivo=olamundo",
                    "tamanho=8",
                    "mtime=1",
                    "listagem=d",
                    "renomeou=e",
                    "sem-arquivo",
                    "fora=proibido",
                ]
    }) && files("\"log\"").is_some_and(|r| r.status == Status::CapabilityDenied("fs"));
    let cases = [
        cases[0],
        cases[1],
        cases[2],
        ("código de saída", exit_codes),
        ("pipe", pipe),
        ("arquivos", files_ok),
    ];
    let mut ok = true;
    for (name, passed) in cases {
        kprintln!("conf u0: {name} → {}", if passed { "ok" } else { "DIVERGIU" });
        ok &= passed;
    }
    if ok {
        gate::pass("CONF u0");
    } else {
        gate::fail("CONF u0", "algum caso da conformance U0 divergiu da Linux Edition");
    }
}

/// Conformance I0 (`proc.kill` e `proc.kill-pid`): o filho `conf-loop` (laço infinito) é encerrado
/// pelo pai; `kill-pid` acha o pid pelo `sysinfo.procs`; sem `proc-admin`, capability negada.
pub fn i0() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::apps;
    use crate::fs::vfs;

    let run = |wasm_path: &str, caps: &str| {
        let wasm = vfs::read(wasm_path).ok()?;
        let m = Manifest::parse(&alloc::format!(
            "name = \"conf-i0\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .ok()?;
        apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 5000)?.result.ok()
    };
    let logs = |r: &sora_appvm::Report| r.logs.iter().map(|(_, m)| m.clone()).collect::<alloc::vec::Vec<_>>();
    let kill = run("/sys/conformance/i0/kill.wasm", "\"log\", \"proc\"")
        .is_some_and(|r| r.status == Status::Ok && logs(&r) == ["kill=ok", "unknown=ok"]);
    let kill_pid = run(
        "/sys/conformance/i0/killpid.wasm",
        "\"log\", \"proc\", \"proc-admin\", \"sysinfo\"",
    )
    .is_some_and(|r| r.status == Status::Ok && logs(&r) == ["kill-pid=ok"]);
    let denied = run("/sys/conformance/i0/killpid.wasm", "\"log\", \"proc\", \"sysinfo\"")
        .is_some_and(|r| r.status == Status::CapabilityDenied("proc-admin"));
    let mut ok = true;
    for (name, passed) in [("kill de filho", kill), ("kill-pid", kill_pid), ("kill-pid sem capability", denied)] {
        kprintln!("conf i0: {name} → {}", if passed { "ok" } else { "DIVERGIU" });
        ok &= passed;
    }
    if ok {
        gate::pass("CONF i0");
    } else {
        gate::fail("CONF i0", "algum caso da conformance I0 divergiu da Linux Edition");
    }
}

/// Conformance P1 e pacotes (I4b, ADR-037): `CONF p1` (caminhos de erro, iguais aos da Linux Edition),
/// `PKG install` (índice e pacote assinados → `/data/apps/pkgecho`), `PKG signature` (adulterado,
/// chave desconhecida, capability reservada, nome do sistema e rollback são recusados, sem deixar
/// nada gravado) e `PKG run` (o app instalado roda por `app_dir` e some ao remover).
pub fn p1() {
    use alloc::string::String;
    use alloc::vec::Vec;

    use sora_appvm::Status;
    use sora_host_common::Manifest;

    use crate::fs::vfs;
    use crate::{apps, pkg};

    const SEED: [u8; 32] = [0x5a; 32];
    const OTHER: [u8; 32] = [0x6b; 32];

    // 1. Conformance P1: só `log` e `pkg`, sem repositório.
    let conf = (|| {
        let wasm = vfs::read("/sys/conformance/p1/pkg.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-p1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"pkg\"]",
        )
        .ok()?;
        let r = apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 5000)?.result.ok()?;
        (r.status == Status::Ok).then(|| r.logs.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>())
    })();
    let want = ["index=erro", "install=erro", "installed=vazio", "remove=erro", "pkg ok"];
    let denied = (|| {
        let wasm = vfs::read("/sys/conformance/p1/pkg.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-p1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\"]",
        )
        .ok()?;
        let r = apps::wait(apps::spawn(m, wasm, 20_000_000).ok()?, 5000)?.result.ok()?;
        Some(r.status == Status::CapabilityDenied("pkg"))
    })();
    if conf.as_deref() == Some(&want.map(String::from)[..]) && denied == Some(true) {
        gate::pass("CONF p1");
    } else {
        kprintln!("conf p1: {conf:?} negada={denied:?}");
        gate::fail("CONF p1", "a conformance P1 divergiu da Linux Edition");
    }

    // 2. Repositório de teste: a chave do editor vai para `/data/etc/pkg-keys`; o estado do
    // anti-rollback começa limpo.
    let _ = vfs::mkdir("/data/etc");
    let _ = vfs::remove(sora_pkg::store::STATE_FILE);
    let key_ok = vfs::write(pkg::KEYS_FILE, alloc::format!("{}\n", sora_pkg::hex(&sora_pkg::public_key(&SEED))).as_bytes()).is_ok();
    let echo = vfs::read("/sys/apps/echo/echo.wasm").unwrap_or_default();
    let toml = |name: &str, ver: &str, caps: &str| {
        alloc::format!("name = \"{name}\"\nversion = \"{ver}\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]\n")
    };
    let make = |name: &str, ver: &str, caps: &str, seed: &[u8; 32]| sora_pkg::build(&toml(name, ver, caps), &echo, seed);
    let index = |gen_: u64, items: &[(&str, &str, &Vec<u8>)], seed: &[u8; 32]| {
        let list: Vec<(&str, &str, String, &[u8])> =
            items.iter().map(|(n, v, b)| (*n, *v, alloc::format!("{n}.sorapkg"), b.as_slice())).collect();
        let refs: Vec<(&str, &str, &str, &[u8])> = list.iter().map(|(n, v, f, b)| (*n, *v, f.as_str(), *b)).collect();
        sora_pkg::build_index("stable", gen_, &refs, seed)
    };

    // 3. PKG install.
    let p1_ = make("pkgecho", "1.0.0", "\"term\"", &SEED);
    let idx1 = index(1, &[("pkgecho", "1.0.0", &p1_)], &SEED);
    let installed = key_ok
        && !echo.is_empty()
        && pkg::index(&idx1).is_ok_and(|t| t.starts_with("stable 1\npkgecho 1.0.0 "))
        && pkg::install("pkgecho", &p1_).as_deref() == Ok("pkgecho 1.0.0")
        && pkg::list() == "pkgecho 1.0.0\n"
        && vfs::exists("/data/apps/pkgecho/app.toml").unwrap_or(false)
        && vfs::exists("/data/apps/pkgecho/pkgecho.wasm").unwrap_or(false);
    let again = pkg::install("pkgecho", &p1_).is_err();
    if installed && again {
        gate::pass("PKG install");
    } else {
        kprintln!("pkg install: chave={key_ok} instalou={installed} reinstalar-recusa={again}");
        gate::fail("PKG install", "o pacote assinado não foi instalado como esperado");
    }

    // 4. PKG signature.
    let evil = make("pkgevil", "1.0.0", "\"term\", \"update\"", &SEED);
    let shell = make("shell", "9.0.0", "\"term\"", &SEED);
    let p11 = make("pkgecho", "1.1.0", "\"term\"", &SEED);
    let idx2 = index(2, &[("pkgevil", "1.0.0", &evil), ("shell", "9.0.0", &shell), ("pkgecho", "1.1.0", &p11)], &SEED);
    let idx_other = index(3, &[("pkgecho", "1.1.0", &p11)], &OTHER);
    let mut tampered = p11.clone();
    let n = tampered.len() - 1;
    tampered[n] ^= 1;
    let unknown_key = pkg::index(&idx_other).is_err();
    let index2 = pkg::index(&idx2).is_ok();
    let rollback = pkg::index(&idx1).is_err_and(|e| e.contains("rollback"));
    let forbidden = pkg::install("pkgevil", &evil).is_err_and(|e| e.contains("update"));
    let system = pkg::install("shell", &shell).is_err_and(|e| e.contains("do sistema"));
    let bad_hash = pkg::install("pkgecho", &tampered).is_err();
    let nothing = !vfs::exists("/data/apps/pkgevil").unwrap_or(false)
        && !vfs::exists("/data/apps/shell").unwrap_or(false)
        && pkg::list() == "pkgecho 1.0.0\n";
    // O pacote verdadeiro 1.1.0 atualiza o 1.0.0.
    let upgrade = pkg::install("pkgecho", &p11).as_deref() == Ok("pkgecho 1.1.0");
    if unknown_key && index2 && rollback && forbidden && system && bad_hash && nothing && upgrade {
        gate::pass("PKG signature");
    } else {
        kprintln!(
            "pkg signature: chave={unknown_key} idx2={index2} rollback={rollback} reservada={forbidden} sistema={system} hash={bad_hash} nada={nothing} upgrade={upgrade}"
        );
        gate::fail("PKG signature", "um pacote ou índice que deveria ser recusado passou (ou o contrário)");
    }

    // 5. PKG run: o app instalado roda pelo mesmo caminho do `proc.run` e some ao remover.
    let ran = (|| {
        let (m, w) = apps::load(&apps::app_dir("pkgecho")).ok()?;
        let opts = apps::Opts { args: alloc::vec![String::from("do-pacote")], ..apps::Opts::default() };
        let f = apps::wait(apps::spawn_opts(m, w, 200_000_000, opts).ok()?, 3000)?;
        (f.result.ok()?.status == Status::Ok).then_some(f.term_output)
    })();
    let removed = pkg::remove("pkgecho").is_ok()
        && apps::app_dir("pkgecho") == "/sys/apps/pkgecho"
        && pkg::list().is_empty()
        && pkg::remove("pkgecho").is_err();
    let _ = vfs::remove(pkg::KEYS_FILE);
    // O gate `CLI pkg` (rede) parte de um repositório novo: sem o estado do anti-rollback deste gate.
    let _ = vfs::remove(sora_pkg::store::STATE_FILE);
    if ran.as_deref() == Some("do-pacote\n") && removed {
        gate::pass("PKG run");
    } else {
        kprintln!("pkg run: saída={ran:?} removido={removed}");
        gate::fail("PKG run", "o app instalado não rodou, ou não foi removido");
    }
}

/// Medidas de partida de tamanho e desempenho (ADR-028): tempo até o primeiro quadro e RAM em uso.
/// Só registram números no log (`[perf] ...`); os gates só exigem que a medida exista.
pub fn perf() {
    const MIB: u64 = 1024 * 1024;
    // Tempo do primeiro quadro (desde a calibração do TSC, logo depois de o escalonador subir).
    for _ in 0..50 {
        if crate::gui::first_frame_ns().is_some() {
            break;
        }
        sched::sleep_ticks(2);
    }
    match crate::gui::first_frame_ns() {
        Some(ns) => {
            kprintln!("[perf] primeiro quadro do desktop: {} ms (desde a calibração do TSC)", ns / 1_000_000);
            gate::pass("PERF boot");
        }
        None => gate::fail("PERF boot", "o compositor não mandou nenhum quadro desenhado"),
    }

    // 16 MiB entre dois processos de ring 3 pelo pipe (`proc.spawn-io`): o pai esvazia o canal
    // enquanto o filho escreve na saída padrão.
    {
        use sora_host_common::Manifest;
        let t0 = crate::time::monotonic_ns();
        let ok = (|| {
            let wasm = crate::fs::vfs::read("/sys/conformance/u0/pipe_perf.wasm").ok()?;
            let m = Manifest::parse(
                "name = \"perf-pipe\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"proc\", \"ipc\"]",
            )
            .ok()?;
            let f = crate::apps::wait(crate::apps::spawn(m, wasm, 3_000_000_000).ok()?, 6000)?;
            let r = f.result.ok()?;
            Some(r.logs.iter().any(|(_, m)| m == "pipe=16777216"))
        })()
        .unwrap_or(false);
        let ns = (crate::time::monotonic_ns() - t0).max(1);
        kprintln!(
            "[perf] pipe: 16 MiB entre dois processos de ring 3 em {} ms ({} MiB/s)",
            ns / 1_000_000,
            16 * 1_000_000_000 / ns
        );
        if ok {
            gate::pass("PERF pipe");
        } else {
            gate::fail("PERF pipe", "os 16 MiB não chegaram pelo pipe");
        }
    }

    let used = |s: &sora_host_common::sysinfo::Stats| (s.mem_total - s.mem_free) / 1024;
    sched::sleep_ticks(20);
    let idle = crate::sysinfo::stats();
    kprintln!(
        "[perf] RAM em uso, desktop parado: {} KiB ({} MiB) de {} MiB; heap do kernel {} KiB; apps {} KiB",
        used(&idle),
        used(&idle) / 1024,
        idle.mem_total / MIB,
        idle.mem_kernel / 1024,
        idle.mem_apps / 1024
    );
    gate::pass("PERF mem idle");

    // Terminal (shell), monitor e calculadora abertos ao mesmo tempo.
    let mut jobs = Vec::new();
    for name in ["shell", "monitor", "calc"] {
        let started = crate::apps::load(&alloc::format!("/sys/apps/{name}"))
            .ok()
            .and_then(|(m, w)| crate::apps::spawn(m, w, 3_000_000_000).ok());
        match started {
            Some(j) => jobs.push(j),
            None => kprintln!("[perf] não iniciou: {name}"),
        }
    }
    sched::sleep_ticks(100);
    let busy = crate::sysinfo::stats();
    kprintln!(
        "[perf] RAM em uso com terminal, monitor e calculadora abertos: {} KiB ({} MiB); +{} KiB sobre o desktop parado; apps {} KiB",
        used(&busy),
        used(&busy) / 1024,
        used(&busy).saturating_sub(used(&idle)),
        busy.mem_apps / 1024
    );
    for j in &jobs {
        if let Some(t) = crate::apps::task_of(*j) {
            crate::process::kill(t);
        }
        let _ = crate::apps::wait(*j, 500);
    }
    if jobs.len() == 3 {
        gate::pass("PERF mem apps");
    } else {
        gate::fail("PERF mem apps", "algum dos três apps não iniciou");
    }
}

/// Apps do lançador (vindos do vibeOS): cada um roda de verdade na sysimg, com teclas roteirizadas.
pub fn desktop_apps() {
    use sora_appvm::Status;

    // Calculadora: 7*6 = 42, depois +8 = 50, 1/0 → erro; as contas saem no log.
    let calc = run_app_events("calc", typed("7*6\n+8\n3/0\n"));
    let calc_ok = calc.as_ref().is_some_and(|f| {
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && app_logs(f)
                == ["calc: 7×6 = 42", "calc: 42+8 = 50", "calc: 3÷0 = erro: Divisão por zero"]
            && frame_looks_drawn(f, 320, 480, 8)
    });
    if calc_ok {
        gate::pass("APP calc");
    } else {
        kprintln!("calc: {:?}", calc.as_ref().map(app_logs));
        gate::fail("APP calc", "a calculadora não calculou/desenhou como esperado");
    }

    // Relógio: aba do cronômetro (tecla 2), inicia/para (Espaço); aba do timer (3) com +1 min (↑).
    let mut ev = typed("2 ");
    ev.extend(typed(" "));
    ev.extend(typed("3"));
    let up = sora_host_common::gfx::InputEvent {
        kind: sora_host_common::gfx::EventKind::KeyDown,
        surface: 1,
        code: 0x52,
        x: 0,
        y: 0,
    };
    ev.push(up);
    ev.extend(typed(" "));
    let clock = run_app_events("clock", ev);
    let clock_ok = clock.as_ref().is_some_and(|f| {
        let logs = app_logs(f);
        f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
            && logs.len() == 2
            && logs[0].starts_with("clock: cronômetro 00:0")
            && logs[1] == "clock: timer iniciado 06:00"
            && frame_looks_drawn(f, 360, 440, 8)
    });
    if clock_ok {
        gate::pass("APP clock");
    } else {
        kprintln!("clock: {:?}", clock.as_ref().map(app_logs));
        gate::fail("APP clock", "o relógio não cronometrou/desenhou como esperado");
    }

    // Monitor: lê as janelas (ele mesmo, pelo menos) e os apps instalados pela ABI.
    let monitor = run_app_events("monitor", Vec::new());
    let counts = monitor.as_ref().and_then(|f| {
        let line = app_logs(f).into_iter().next()?;
        let rest = line.strip_prefix("monitor: ")?;
        let (wins, apps) = rest.split_once(" janela(s), ")?;
        let apps = apps.strip_suffix(" app(s)")?;
        Some((wins.parse::<u32>().ok()?, apps.parse::<u32>().ok()?))
    });
    let monitor_ok = counts.is_some_and(|(w, a)| w >= 1 && a >= 10)
        && monitor.as_ref().is_some_and(|f| {
            f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && frame_looks_drawn(f, 760, 520, 8)
                && app_logs(f).get(1).is_some_and(|l| l.starts_with("monitor: ") && l.ends_with(" CPU(s)") && !l.starts_with("monitor: 0 processo"))
        });
    if monitor_ok {
        gate::pass("APP monitor");
    } else {
        kprintln!("monitor: {:?} {:?}", counts, monitor.as_ref().map(app_logs));
        gate::fail("APP monitor", "o monitor não listou janelas/apps nem desenhou");
    }

    // Notas: escreve duas notas (Ctrl+N cria a segunda) e confere os arquivos na pasta pessoal.
    {
        use sora_host_common::fs::Fs;
        let mut hfs = crate::fs::home::HomeFs;
        for f in ["notas/n0001.txt", "notas/n0002.txt", "notas/n0003.txt"] {
            let _ = hfs.remove(f);
        }
        let mut ev = typed("ola\nmundo");
        let ctrl = |code: u32, down: bool| sora_host_common::gfx::InputEvent {
            kind: if down { sora_host_common::gfx::EventKind::KeyDown } else { sora_host_common::gfx::EventKind::KeyUp },
            surface: 1,
            code,
            x: 0,
            y: 0,
        };
        ev.extend([ctrl(0xE0, true), ctrl(0x11, true), ctrl(0x11, false), ctrl(0xE0, false)]);
        ev.extend(typed("segunda"));
        let notes = run_app_events("notes", ev);
        let a = hfs.read("notas/n0001.txt");
        let b = hfs.read("notas/n0002.txt");
        let notes_ok = notes.as_ref().is_some_and(|f| {
            f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && frame_looks_drawn(f, 640, 440, 8)
        }) && a.as_deref() == Ok(&b"ola\nmundo"[..])
            && b.as_deref() == Ok(&b"segunda"[..]);
        // Reabre: carrega as duas notas e salva uma terceira (Ctrl+N) vazia.
        let reopen = run_app_events("notes", Vec::new());
        let reopen_ok = reopen.as_ref().is_some_and(|f| app_logs(f).first().map(|s| s.as_str()) == Some("notas: 2 nota(s)"));
        for f in ["notas/n0001.txt", "notas/n0002.txt", "notas/n0003.txt"] {
            let _ = hfs.remove(f);
        }
        if notes_ok && reopen_ok {
            gate::pass("APP notes");
        } else {
            kprintln!("notes: {a:?} {b:?} {:?}", reopen.as_ref().map(app_logs));
            gate::fail("APP notes", "as notas não foram gravadas/recarregadas na pasta pessoal");
        }
    }

    // Arquivos: Ctrl+N abre o campo, digita o nome, Enter cria a pasta na pasta pessoal.
    {
        use sora_host_common::fs::Fs;
        let mut hfs = crate::fs::home::HomeFs;
        let _ = hfs.remove("fotos");
        let k = |code: u32, down: bool| sora_host_common::gfx::InputEvent {
            kind: if down { sora_host_common::gfx::EventKind::KeyDown } else { sora_host_common::gfx::EventKind::KeyUp },
            surface: 1,
            code,
            x: 0,
            y: 0,
        };
        let mut ev = alloc::vec![k(0xE0, true), k(0x11, true), k(0x11, false), k(0xE0, false)];
        ev.extend(typed("fotos\n"));
        let files = run_app_events("files", ev);
        let made = hfs.list("").map(|v| v.iter().any(|e| e.name == "fotos" && e.is_dir)).unwrap_or(false);
        let logs = files.as_ref().map(app_logs).unwrap_or_default();
        let files_ok = made
            && logs.iter().any(|l| l == "arquivos: criou fotos")
            && logs.iter().any(|l| l.starts_with("arquivos: pasta /data/home ("))
            && files.as_ref().is_some_and(|f| frame_looks_drawn(f, 760, 500, 8));
        let _ = hfs.remove("fotos");
        if files_ok {
            gate::pass("APP files");
        } else {
            kprintln!("files: made={made} {logs:?} {:?}", files.as_ref().map(|f| f.result.as_ref().map(|r| r.status.clone())));
            gate::fail("APP files", "o gerenciador não listou/criou a pasta na pasta pessoal");
        }
    }

    // Editor: digita, Ctrl+S abre "Salvar como" (nome padrão), Enter grava na pasta pessoal.
    {
        use sora_host_common::fs::Fs;
        let mut hfs = crate::fs::home::HomeFs;
        let _ = hfs.remove("sem-titulo.txt");
        let k = |code: u32, down: bool| sora_host_common::gfx::InputEvent {
            kind: if down { sora_host_common::gfx::EventKind::KeyDown } else { sora_host_common::gfx::EventKind::KeyUp },
            surface: 1,
            code,
            x: 0,
            y: 0,
        };
        let mut ev = typed("ola\nmundo");
        ev.extend([k(0xE0, true), k(0x16, true), k(0x16, false), k(0xE0, false)]);
        ev.extend(typed("\n"));
        let ed = run_app_events("editor", ev);
        let saved = hfs.read("sem-titulo.txt").ok();
        let logs = ed.as_ref().map(app_logs).unwrap_or_default();
        let ok = saved.as_deref() == Some(&b"ola\nmundo"[..])
            && logs.iter().any(|l| l.starts_with("editor: salvou sem-titulo.txt"))
            && ed.as_ref().is_some_and(|f| frame_looks_drawn(f, 800, 540, 8));
        let _ = hfs.remove("sem-titulo.txt");
        if ok {
            gate::pass("APP editor");
        } else {
            kprintln!("editor: {saved:?} {logs:?}");
            gate::fail("APP editor", "o editor não gravou o texto digitado na pasta pessoal");
        }
    }

    // Gradiente contínuo: anima até receber Close (o gate manda Close logo no início).
    {
        let g = run_app_events("degrade", Vec::new());
        let ok = g.as_ref().is_some_and(|f| {
            f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && app_logs(f).first().map(|s| s.as_str()) == Some("gradiente: animação contínua")
                && frame_looks_drawn(f, 480, 320, 8)
        });
        if ok {
            gate::pass("APP degrade");
        } else {
            kprintln!("degrade: {:?}", g.as_ref().map(app_logs));
            gate::fail("APP degrade", "o gradiente contínuo não desenhou/encerrou");
        }
    }

    // Fotos: grava um PPM 4×2 (esquerda vermelha, direita azul) e abre no app; confere os pixels.
    {
        use sora_host_common::fs::Fs;
        let mut hfs = crate::fs::home::HomeFs;
        let mut ppm = b"P6 4 2 255\n".to_vec();
        for _ in 0..2 {
            ppm.extend([255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255]);
        }
        let wrote = hfs.write("t.ppm", &ppm).is_ok();
        let photos = (|| {
            let (m, w) = crate::apps::load("/sys/apps/photos").ok()?;
            let events = alloc::vec![sora_host_common::gfx::InputEvent {
                kind: sora_host_common::gfx::EventKind::Close,
                surface: 1,
                code: 0,
                x: 0,
                y: 0,
            }];
            let opts = crate::apps::Opts { args: alloc::vec![alloc::string::String::from("t.ppm")], events, ..crate::apps::Opts::default() };
            crate::apps::wait(crate::apps::spawn_opts(m, w, 800_000_000, opts).ok()?, 6000)
        })();
        let _ = hfs.remove("t.ppm");
        let pixel = |f: &crate::apps::Finished, x: usize, y: usize| {
            f.frames.first().map(|fr| {
                let i = (y * fr.width as usize + x) * 4;
                [fr.pixels[i], fr.pixels[i + 1], fr.pixels[i + 2]]
            })
        };
        let photos_ok = wrote
            && photos.as_ref().is_some_and(|f| {
                app_logs(f).first().map(|s| s.as_str()) == Some("fotos: t.ppm 4x2")
                    && frame_looks_drawn(f, 640, 480, 4)
                    && pixel(f, 320 - 6, 222) == Some([0, 0, 255])
                    && pixel(f, 320 + 6, 222) == Some([255, 0, 0])
            });
        if photos_ok {
            gate::pass("APP photos");
        } else {
            kprintln!("photos: wrote={wrote} {:?}", photos.as_ref().map(|f| (app_logs(f), pixel(f, 314, 222), pixel(f, 326, 222))));
            gate::fail("APP photos", "o Fotos não decodificou/mostrou a imagem esperada");
        }
    }

    // Terminal de janela: roda o `sh --stdio` por pipes; o roteiro digita um pipeline e a tela
    // (grade) sai no log quando o `sh` imprime `fim`.
    {
        use sora_host_common::gfx::{EventKind, InputEvent};
        let mut events = typed("echo oi | cat; echo fi''m\n");
        events.push(InputEvent { kind: EventKind::Close, surface: 1, code: 0, x: 0, y: 0 });
        let term = (|| {
            let (m, w) = crate::apps::load("/sys/apps/terminal").ok()?;
            let opts = crate::apps::Opts { args: alloc::vec![alloc::string::String::from("--selftest")], events, ..crate::apps::Opts::default() };
            crate::apps::wait(crate::apps::spawn_opts(m, w, 3_000_000_000, opts).ok()?, 6000)
        })();
        let term_ok = term.as_ref().is_some_and(|f| {
            let logs = app_logs(f);
            let at = |s: &str| logs.iter().position(|l| l == s);
            f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && logs.iter().any(|l| l.starts_with("term: $ echo oi | cat; echo fi''m"))
                && at("term: oi").is_some()
                && at("term: fim").is_some_and(|i| i > at("term: oi").unwrap_or(usize::MAX))
                && frame_looks_drawn(f, 736, 448, 4)
        });
        if term_ok {
            gate::pass("TERM app");
        } else {
            kprintln!("terminal: {:?}", term.as_ref().map(app_logs));
            gate::fail("TERM app", "o terminal de janela não rodou o sh por pipes como esperado");
        }
    }

    // Terminal: redimensionar a janela (`Resize` → `surface.resize` → quadro no tamanho novo) e a
    // rolagem da roda / PageUp (`Scroll`) chegam ao app; o histórico ganha linhas e o quadro final
    // tem o tamanho pedido.
    {
        use sora_host_common::gfx::{EventKind, InputEvent};
        let mut events = typed("for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do echo l$i; done\n");
        events.push(InputEvent { kind: EventKind::Resize, surface: 1, code: 0, x: 480, y: 300 });
        events.push(InputEvent { kind: EventKind::Scroll, surface: 1, code: 0, x: 0, y: -96 });
        events.push(InputEvent { kind: EventKind::Scroll, surface: 1, code: 0, x: 0, y: 96 });
        events.push(InputEvent { kind: EventKind::Close, surface: 1, code: 0, x: 0, y: 0 });
        let term = (|| {
            let (m, w) = crate::apps::load("/sys/apps/terminal").ok()?;
            let opts = crate::apps::Opts { args: alloc::vec![alloc::string::String::from("--selftest")], events, ..crate::apps::Opts::default() };
            crate::apps::wait(crate::apps::spawn_opts(m, w, 3_000_000_000, opts).ok()?, 6000)
        })();
        let ok = term.as_ref().is_some_and(|f| {
            f.result.as_ref().ok().map(|r| r.status.clone()) == Some(Status::Ok)
                && f.frames.first().is_some_and(|fr| (fr.width, fr.height) == (480, 300))
        });
        if ok {
            gate::pass("TERM resize");
        } else {
            kprintln!("terminal resize: {:?}", term.as_ref().map(|f| (f.frames.first().map(|fr| (fr.width, fr.height)), app_logs(f))));
            gate::fail("TERM resize", "o terminal não redimensionou a superfície ao receber `Resize`");
        }
    }
}

/// Preferências do sistema (`sora:app/settings`): conformance S1 em ring 3, o app Configurações
/// mudando tema/fuso/layout de verdade e o layout ABNT2 traduzindo as teclas do terminal.
pub fn settings() {
    use sora_appvm::Status;
    use sora_host_common::Manifest;
    use sora_host_common::gfx::{EventKind, InputEvent};
    use sora_host_common::keys::{Key, Layout};

    use crate::{apps, settings};

    let defaults = || {
        for (k, v) in [("theme", "dark"), ("layout", "us"), ("utc-offset", "0"), ("clock-24h", "true"), ("language", "pt-BR")] {
            let _ = settings::set(k, v);
        }
    };
    defaults();

    // 1. Conformance S1 (a mesma da Linux Edition): validação e valores reais do kernel.
    let conf = (|| {
        let wasm = crate::fs::vfs::read("/sys/conformance/s1/settings.wasm").ok()?;
        let m = Manifest::parse(
            "name = \"conf-s1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"settings\"]",
        )
        .ok()?;
        let f = apps::wait(apps::spawn_opts(m, wasm, 5_000_000, apps::Opts::default()).ok()?, 3000)?;
        f.result.as_ref().ok().filter(|r| r.status == Status::Ok)?;
        Some(app_logs(&f))
    })();
    let want = [
        "theme=dark",
        "theme=light",
        "layout=us",
        "tema inválido: azul (use dark ou light)",
        "preferência desconhecida: zoom",
        "vazio",
        "settings ok",
    ];
    if conf.as_deref() == Some(&want.map(alloc::string::String::from)[..]) && settings::current().dark {
        gate::pass("CONF s1");
    } else {
        kprintln!("conf s1: {conf:?}");
        gate::fail("CONF s1", "a conformance S1 divergiu da Linux Edition");
    }
    defaults();

    // 2. O app Configurações: cliques reais mudam as preferências do kernel.
    let click = |x: i32, y: i32| InputEvent { kind: EventKind::PointerDown, surface: 1, code: 1, x, y };
    let ev = alloc::vec![
        click(84, 127),  // Aparência
        click(484, 159), // Claro
        click(84, 171),  // Data e hora
        click(286, 193), // Brasília
        click(84, 215),  // Teclado
        click(384, 173), // ABNT2
    ];
    let app = run_app_events("settings", ev);
    let p = settings::current();
    let logs = app.as_ref().map(app_logs).unwrap_or_default();
    let ok = !p.dark
        && p.utc_offset_min == -180
        && p.layout == Layout::BrAbnt2
        && logs == ["config: theme=light", "config: utc-offset=-180", "config: layout=br-abnt2"]
        && app.as_ref().is_some_and(|f| frame_looks_drawn(f, 600, 460, 8));
    if ok {
        gate::pass("APP settings");
    } else {
        kprintln!("settings: {p:?} {logs:?}");
        gate::fail("APP settings", "o app Configurações não alterou as preferências do sistema");
    }

    // 3. Com ABNT2: a tecla do `;` (HID 0x33) dá `ç`; acento morto + letra compõe `ã`.
    let ccedilla = crate::input::term_keys(0x33, false, false, false);
    let keys_ok = ccedilla[0] == Some(Key::char('ç')) && ccedilla[1].is_none();
    // Camada AltGr do ABNT2 (I3): AltGr+1 = ¹, AltGr+Q = `/`, AltGr+Shift não existe; sem AltGr, normal.
    let sup1 = crate::input::term_keys(0x1E, false, false, true);
    let slash = crate::input::term_keys(0x14, false, false, true);
    let plain_q = crate::input::term_keys(0x14, false, false, false);
    let altgr_abnt = sup1 == [None, Some(Key::char('¹'))]
        && slash == [None, Some(Key::char('/'))]
        && plain_q[0] == Some(Key::char('q'));
    // Layout US devolve `;`.
    defaults();
    // No layout US o AltGr não muda nada.
    let us_altgr = crate::input::term_keys(0x1E, false, false, true);
    if altgr_abnt && us_altgr[0] == Some(Key::char('1')) {
        gate::pass("KBD altgr");
    } else {
        kprintln!("settings: altgr {sup1:?} {slash:?} {plain_q:?} us={us_altgr:?}");
        gate::fail("KBD altgr", "a camada AltGr do ABNT2 não traduziu as teclas");
    }
    let semi = crate::input::term_keys(0x33, false, false, false);
    if keys_ok && semi[0] == Some(Key::char(';')) && crate::input::layout() == Layout::Us {
        gate::pass("SET keyboard layout");
    } else {
        kprintln!("settings: ç={ccedilla:?} ;={semi:?}");
        gate::fail("SET keyboard layout", "o layout ABNT2 não traduziu as teclas");
    }
    // Idioma (I3): valor padrão, troca, rejeição de código desconhecido e aceite de apelidos.
    let lang_default = settings::get("language") == "pt-BR";
    let set_en = settings::set("language", "en").is_ok() && settings::get("language") == "en";
    let rejected = settings::set("language", "klingon").is_err() && settings::get("language") == "en";
    let alias = settings::set("language", "pt").is_ok() && settings::get("language") == "pt-BR";
    if lang_default && set_en && rejected && alias {
        gate::pass("SET language");
    } else {
        kprintln!("settings: idioma padrão={lang_default} en={set_en} rejeita={rejected} apelido={alias}");
        gate::fail("SET language", "a preferência de idioma não validou ou não persistiu");
    }
    defaults();
}

/// `sora:app/sysinfo` e nomes longos (ADR-026): conformance Y1 em ring 3, árvore, renomear com
/// data de modificação e estatísticas reais do kernel.
pub fn sysinfo() {
    use sora_host_common::Manifest;
    use sora_host_common::fs::Fs;

    use crate::{apps, sysinfo};

    // 1. Conformance Y1 (a mesma da Linux Edition).
    let conf = (|| {
        let wasm = crate::fs::vfs::read("/sys/conformance/y1/sysinfo.wasm")
            .inspect_err(|e| kprintln!("y1: leitura: {e:?}"))
            .ok()?;
        let m = Manifest::parse(
            "name = \"conf-y1\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"sysinfo\"]",
        )
        .ok()?;
        let f = apps::wait(
            apps::spawn_opts(m, wasm, 5_000_000, apps::Opts::default())
                .inspect_err(|e| kprintln!("y1: spawn: {e:?}"))
                .ok()?,
            3000,
        )?;
        f.result
            .as_ref()
            .inspect(|r| kprintln!("y1: status {:?}", r.status))
            .inspect_err(|e| kprintln!("y1: erro {e:?}"))
            .ok()
            .filter(|r| r.status == sora_appvm::Status::Ok)?;
        Some(app_logs(&f))
    })();
    let want = ["raiz ok", "volume ok", "só a pasta pessoal pode ser alterada", "stats ok", "sysinfo ok"];
    if conf.as_deref() == Some(&want.map(alloc::string::String::from)[..]) {
        gate::pass("CONF y1");
    } else {
        kprintln!("conf y1: {conf:?}");
        gate::fail("CONF y1", "a conformance Y1 divergiu da Linux Edition");
    }

    // 2. Nomes longos + renomear + data de modificação, pela árvore do sistema.
    let mut home = crate::fs::home::HomeFs;
    let r = (|| -> Result<(), alloc::string::String> {
        home.mkdir("Documents").map_err(|e| alloc::format!("mkdir: {e}"))?;
        home.write("Documents/Relatório final.txt", b"ola").map_err(|e| alloc::format!("write: {e}"))?;
        let l = sysinfo::list("/data/home/Documents")?;
        if l.len() != 1 || l[0].name != "Relatório final.txt" || l[0].size != 3 {
            return Err(alloc::format!("listagem: {l:?}"));
        }
        sysinfo::rename("/data/home/Documents/Relatório final.txt", "/data/home/Documents/Final.txt")?;
        let l = sysinfo::list("/data/home/Documents")?;
        if l.len() != 1 || l[0].name != "Final.txt" {
            return Err(alloc::format!("depois de renomear: {l:?}"));
        }
        if home.read("Documents/Final.txt").map_err(|e| alloc::format!("{e}"))? != b"ola" {
            return Err("conteúdo mudou".into());
        }
        // Fora da pasta pessoal: recusa.
        if sysinfo::rename("/sys/bin/x", "/sys/bin/y").is_ok() {
            return Err("renomeou fora da pasta pessoal".into());
        }
        let root = sysinfo::list("/")?;
        if !root.iter().any(|e| e.name == "data" && e.is_dir) || !root.iter().any(|e| e.name == "bin") {
            return Err(alloc::format!("raiz: {root:?}"));
        }
        let v = sysinfo::volume("/data")?;
        if v.total == 0 || v.free > v.total || v.read_only {
            return Err(alloc::format!("volume de dados: {v:?}"));
        }
        if !sysinfo::volume("/bin")?.read_only {
            return Err("/bin deveria ser somente leitura".into());
        }
        home.remove("Documents/Final.txt").map_err(|e| alloc::format!("{e}"))?;
        home.remove("Documents").map_err(|e| alloc::format!("{e}"))?;
        Ok(())
    })();
    match r {
        Ok(()) => gate::pass("SYS tree"),
        Err(e) => {
            kprintln!("sys tree: {e}");
            gate::fail("SYS tree", "árvore/volumes/renomear/nomes longos falharam");
        }
    }

    // 3. Estatísticas: memória coerente, tempo andando e a CPU medida de verdade.
    let a = sysinfo::stats();
    let t0 = crate::time::monotonic_ns();
    while crate::time::monotonic_ns() - t0 < 600_000_000 {
        core::hint::spin_loop();
    }
    let b = sysinfo::stats();
    let procs = sysinfo::procs();
    let ok = a.mem_total > 0
        && b.mem_free <= b.mem_total
        && b.uptime_ms > a.uptime_ms
        && b.switches >= a.switches
        && b.cpus >= 1
        && !procs.is_empty()
        && procs.iter().any(|p| p.cpu_permille > 0)
        && b.cpu_permille > 0;
    if ok {
        gate::pass("SYS stats");
    } else {
        kprintln!("sys stats: {a:?} {b:?} procs {}", procs.len());
        gate::fail("SYS stats", "estatísticas do sistema inconsistentes");
    }
}

// --- U4b: sockets para apps ------------------------------------------------------------

/// Porta UDP do servidor de eco do xtask no host (`UDP_ECHO_PORT` em `xtask/src/core.rs`).
pub const UDP_ECHO_PORT: u16 = 47125;
/// Porta em que o gate escuta (o QEMU a encaminha de `127.0.0.1:SOCK_LISTEN_PORT` do host;
/// `SOCK_LISTEN_PORT` em `xtask/src/core.rs`).
pub const SOCK_LISTEN_PORT: u16 = 47126;
/// Porta do host em que ninguém escuta (conexão recusada).
const SOCK_CLOSED_PORT: u16 = 47129;

/// Gates `NET sock tcp`, `NET sock udp` e `NET sock icmp` (U4b, ADR-032): as chamadas de
/// `sora:app/net` passam pelo formato de fio da syscall `net` (`wire::Remote` → `sock::serve`),
/// exatamente como o runtime de ring 3 faz, contra servidores do xtask no host.
pub fn u4() {
    use sora_host_common::net::wire::Remote;
    use sora_host_common::net::{Net, TIMEOUT};

    use crate::net::sock;

    /// "Processo" dono dos sockets do teste (não precisa existir na tabela de processos).
    const OWNER: usize = usize::MAX - 7;
    let host = "10.0.2.2";
    let mut net = Remote(|req: &[u8]| sock::serve(OWNER, req));

    if crate::net::config().is_none() {
        for g in ["NET sock tcp", "NET sock udp", "NET sock icmp"] {
            gate::fail(g, "a rede não está configurada (DHCP)");
        }
        return;
    }

    // --- TCP: eco no host, recusa, e servidor (aceitar) -------------------------------
    let mut why = "";
    let link = net.link();
    if !link.as_ref().is_ok_and(|l| l.up && !l.address.is_empty() && l.mac.len() == 17) {
        why = "link não reporta a interface configurada";
    }
    if why.is_empty() {
        match net.tcp_connect(host, ECHO_PORT, 3000) {
            Ok(s) => {
                let msg = b"SORAOS-SOCK\n";
                let sent = net.tcp_send(s, msg);
                let mut got = Vec::new();
                while got.len() < msg.len() {
                    match net.tcp_recv(s, 64, 3000) {
                        Ok(b) if !b.is_empty() => got.extend_from_slice(&b),
                        _ => break,
                    }
                }
                net.close(s);
                if sent != Ok(msg.len() as u32) || got != msg {
                    why = "o eco TCP do host voltou diferente do enviado";
                }
            }
            Err(e) => {
                kprintln!("[net] sock tcp connect: {e}");
                why = "não conectou ao servidor de eco do host";
            }
        }
    }
    if why.is_empty() {
        // Prazo largo. No host Windows o slirp não repassa o RST: lá "tempo esgotado" também vale.
        let r = net.tcp_connect(host, SOCK_CLOSED_PORT, 10_000);
        let err = r.as_ref().err().map(alloc::string::String::as_str);
        let windows_timeout = crate::qemu::host_windows() && err == Some("tempo esgotado");
        if err != Some("conexão recusada") && !windows_timeout {
            kprintln!("[net] sock tcp refused: {r:?}");
            why = "porta fechada não deu 'conexão recusada'";
        }
    }
    if why.is_empty() {
        // Servidor: o xtask conecta em 127.0.0.1:SOCK_LISTEN_PORT (encaminhado pelo QEMU).
        match net.tcp_listen(SOCK_LISTEN_PORT) {
            Ok(l) => {
                if net.tcp_listen(SOCK_LISTEN_PORT).is_ok() {
                    why = "a mesma porta aceitou dois servidores";
                }
                match net.tcp_accept(l, 20_000) {
                    Ok(c) => {
                        let hello = net.tcp_recv(c, 64, 5000);
                        let sent = net.tcp_send(c, b"SORAOS-SERVER\n");
                        net.close(c);
                        if hello.as_deref() != Ok(&b"SORAOS-CLIENT\n"[..]) || sent != Ok(14) {
                            kprintln!("[net] sock tcp accept: {hello:?} {sent:?}");
                            why = "o cliente do host não trocou as mensagens esperadas";
                        }
                    }
                    Err(e) => {
                        kprintln!("[net] sock tcp accept: {e}");
                        why = "ninguém conectou no servidor em 20 s";
                    }
                }
                net.close(l);
            }
            Err(e) => {
                kprintln!("[net] sock tcp listen: {e}");
                why = "não abriu o servidor";
            }
        }
    }
    if why.is_empty() {
        // Fim do processo: tudo que sobrou fecha.
        let _ = net.tcp_listen(SOCK_LISTEN_PORT);
        let _ = net.udp_bind(40_001);
        if sock::open_count(OWNER) != 2 {
            why = "contagem de sockets abertos errada";
        }
        sock::close_all(OWNER);
        if sock::open_count(OWNER) != 0 {
            why = "close_all não fechou os sockets do processo";
        }
        if net.tcp_recv(1, 1, 0).is_ok() {
            why = "socket de outro dono acessível";
        }
    }
    if why.is_empty() {
        gate::pass("NET sock tcp");
    } else {
        gate::fail("NET sock tcp", why);
    }

    // --- UDP -------------------------------------------------------------------------
    let mut why = "";
    match net.udp_bind(40_002) {
        Ok(u) => {
            if net.udp_bind(40_002).is_ok() {
                why = "a mesma porta UDP aceitou dois sockets";
            }
            let sent = net.udp_send_to(u, host, UDP_ECHO_PORT, b"SORAOS-UDP");
            let got = net.udp_recv_from(u, 64, 3000);
            match got {
                Ok(d) if sent == Ok(10) && d.data == b"SORAOS-UDP" && d.from == host && d.port == UDP_ECHO_PORT => {}
                other => {
                    kprintln!("[net] sock udp: {sent:?} {other:?}");
                    why = "o eco UDP do host não voltou";
                }
            }
            if why.is_empty() && net.udp_recv_from(u, 64, 50).err().as_deref() != Some(TIMEOUT) {
                why = "recv sem dados não deu 'tempo esgotado'";
            }
            net.close(u);
            if net.udp_bind(40_002).map(|x| net.close(x)).is_err() {
                why = "a porta UDP não voltou após close";
            }
        }
        Err(e) => {
            kprintln!("[net] sock udp bind: {e}");
            why = "não abriu o socket UDP";
        }
    }
    if why.is_empty() {
        gate::pass("NET sock udp");
    } else {
        gate::fail("NET sock udp", why);
    }

    // --- ICMP ------------------------------------------------------------------------
    match net.ping(host, 3000) {
        Ok(ms) => {
            kprintln!("[net] ping {host}: {ms} ms");
            gate::pass("NET sock icmp");
        }
        Err(e) => {
            kprintln!("[net] ping {host}: {e}");
            gate::fail("NET sock icmp", "o gateway não respondeu ao eco ICMP");
        }
    }
}

/// Gates `CLI host`, `CLI ping`, `CLI nc` e `CLI curl` (U4c): as ferramentas de rede reais, em
/// ring 3 (`wire` → syscall `net` → pilha), pelo `sh`, contra os servidores do xtask no host.
pub fn u4c() {
    use alloc::string::String;

    use sora_appvm::Status;

    use crate::apps;

    if crate::net::config().is_none() {
        for g in ["CLI host", "CLI ping", "CLI nc", "CLI curl", "TLS ok", "TLS reject", "CLI pkg"] {
            gate::fail(g, "a rede não está configurada (DHCP)");
        }
        return;
    }
    let run = |script: &str| {
        let (m, w) = apps::load("/sys/apps/sh").ok()?;
        let opts = apps::Opts {
            args: alloc::vec![String::from("-c"), String::from(script)],
            term_input: Some(Vec::new()),
            ..apps::Opts::default()
        };
        let id = apps::spawn_opts(m, w, 600_000_000, opts).ok()?;
        let Some(f) = apps::wait(id, 20_000) else {
            kprintln!("[net] u4c: o sh não terminou no prazo");
            return None;
        };
        match f.result {
            Ok(r) => Some((r.status, f.term_output)),
            Err(e) => {
                kprintln!("[net] u4c: erro do runtime: {e:?}; saída até aqui: {:?}", f.term_output);
                None
            }
        }
    };
    let check = |gate_name: &'static str, script: &str, want: &str, why: &'static str| {
        let r = run(script);
        let passed = r.as_ref().is_some_and(|(s, o)| *s == Status::Ok && o == want);
        kprintln!("{gate_name} → {}", if passed { "ok" } else { "DIVERGIU" });
        if !passed {
            kprintln!("{gate_name}: obtido {:?}", r);
        }
        if passed {
            gate::pass(gate_name);
        } else {
            gate::fail(gate_name, why);
        }
    };
    check(
        "CLI host",
        "host 10.0.2.2; ifconfig | grep -c 'rede: ativa'; ifconfig | grep endere",
        "10.0.2.2 é um endereço IPv4\n1\nendereço: 10.0.2.15/24\n",
        "host/ifconfig divergiram do esperado",
    );
    check(
        "CLI ping",
        "ping -c 2 10.0.2.2 | tail -n 1",
        "--- 10.0.2.2: 2 enviados, 2 recebidos, 0% de perda\n",
        "o ping não chegou ao gateway",
    );
    check(
        "CLI nc",
        "echo SORAOS-NC | nc -w 2 10.0.2.2 47123; echo SORAOS-UDP | nc -u -w 2 10.0.2.2 47125; \\
         echo x | nc -w 2 10.0.2.2 47129 2>/dev/null; echo rc=$?",
        "SORAOS-NC\nSORAOS-UDP\nrc=1\n",
        "o nc divergiu do esperado (eco TCP/UDP do host ou recusa)",
    );
    check(
        "CLI curl",
        "curl -s http://10.0.2.2:47124/ola.txt; curl -sf http://10.0.2.2:47124/nada.txt 2>/dev/null; echo rc=$?; \\
         wget -q -O - http://10.0.2.2:47124/ola.txt; curl -s -o got http://10.0.2.2:47124/ola.txt; cat got; rm got",
        "SORAOS-HTTP\nrc=22\nSORAOS-HTTP\nSORAOS-HTTP\n",
        "curl/wget divergiram do esperado contra o servidor do host",
    );
    // U5c: HTTPS com TLS 1.3 em ring 3. Servidores no host (xtask): 47127 com certificado da CA de
    // teste para 10.0.2.2; 47128 com uma CA desconhecida; 47130 com a CA de teste mas outro nome.
    check(
        "TLS ok",
        "curl -s https://10.0.2.2:47127/ola.txt; wget -q -O - https://10.0.2.2:47127/ola.txt; \\
         curl -sf https://10.0.2.2:47127/nada.txt 2>/dev/null; echo rc=$?",
        "SORAOS-HTTP\nSORAOS-HTTP\nrc=22\n",
        "o HTTPS não chegou ao servidor de teste (handshake TLS 1.3 ou certificado)",
    );
    check(
        "TLS reject",
        "curl -s https://10.0.2.2:47128/ola.txt 2>/dev/null; echo rc=$?; \\
         curl -s https://10.0.2.2:47130/ola.txt 2>/dev/null; echo rc=$?; \\
         wget -q -O - https://10.0.2.2:47128/ola.txt 2>/dev/null; echo rc=$?",
        "rc=60\nrc=60\nrc=5\n",
        "o TLS aceitou uma CA desconhecida ou um nome errado",
    );
    // I4c: o `pkg` baixa do repositório de teste do xtask (assinado com a chave de teste da sysimg),
    // o sistema confere e instala; o app instalado roda pelo `sh` e some ao remover.
    // O disco de dados persiste entre execuções: parte sem o estado do anti-rollback de um repositório anterior.
    let _ = crate::fs::vfs::remove(sora_pkg::store::STATE_FILE);
    check(
        "CLI pkg",
        "pkg list; pkg update http://10.0.2.2:47124/; pkg install pkgdemo; pkg list; pkgdemo vindo-do-pacote; \\
         pkg remove pkgdemo; pkg list; pkg install nada 2>/dev/null; echo rc=$?; pkg remove pkgdemo 2>/dev/null; echo rc=$?",
        "nenhum pacote instalado\nrepositório http://10.0.2.2:47124/\ncanal stable, geração 1: 1 pacote(s)\n  pkgdemo 1.0.0\n\
         instalado: pkgdemo 1.0.0\npkgdemo 1.0.0\nvindo-do-pacote\nremovido: pkgdemo\nnenhum pacote instalado\nrc=1\nrc=1\n",
        "o pkg não instalou, rodou ou removeu o pacote do repositório de teste",
    );
}

/// `BOOT splash` (I2): a animação de boot desenha o último quadro (o planeta fica no centro da
/// tela), termina e devolve o framebuffer: a tela volta limpa e o console segue escrevendo.
pub fn splash() {
    use crate::drivers::fb;

    if !crate::splash::play(0) {
        gate::fail("BOOT splash", "sem framebuffer");
        return;
    }
    let (w, h) = fb::with_canvas(|c| (c.width(), c.height())).unwrap_or((0, 0));
    let (px, py) = sora_splash::planet_center(w, h);
    let center = fb::with_canvas(|c| c.get(px, py)).flatten();
    let drawn = center.is_some_and(|p| p != sora_splash::BG);
    crate::splash::finish();
    let cleared = fb::with_canvas(|c| c.get(px, py)).flatten() == Some(sora_splash::BG);
    kprintln!("splash: {w}x{h}, planeta {center:?}, limpa {cleared}");
    if drawn && cleared {
        gate::pass("BOOT splash");
    } else {
        gate::fail("BOOT splash", "a animação não desenhou o quadro final ou não devolveu a tela");
    }
}

/// Gates `RNG closed` e `RNG virtio` (U5a): o aleatório "seguro" falha fechado sem entropia de
/// hardware e o virtio-rng alimenta o gerador do kernel.
pub fn u5a() {
    use crate::drivers::virtio;
    use crate::rng::{self, Generator, NoEntropy};

    // Gerador fraco: recusa e deixa o buffer zerado; depois de `mix`, entrega bytes distintos.
    let mut g = Generator::weak([7; 32]);
    let mut b = [0xAA_u8; 32];
    let closed = g.fill_secure(&mut b) == Err(NoEntropy) && b == [0; 32] && !g.is_strong();
    g.mix(&[1, 2, 3]);
    let (mut c, mut d) = ([0_u8; 32], [0_u8; 32]);
    let open = g.fill_secure(&mut c).is_ok() && g.fill_secure(&mut d).is_ok() && c != d && c != [0; 32];
    // A entropia misturada muda a saída (mesma semente fraca, entropias diferentes).
    let (mut g1, mut g2) = (Generator::weak([7; 32]), Generator::weak([7; 32]));
    g1.mix(&[1]);
    g2.mix(&[2]);
    let (mut o1, mut o2) = ([0_u8; 16], [0_u8; 16]);
    let _ = (g1.fill_secure(&mut o1), g2.fill_secure(&mut o2));
    kprintln!("rng: fecha sem entropia {closed}, abre depois do mix {open}, entropias diferentes {}", o1 != o2);
    if closed && open && o1 != o2 {
        gate::pass("RNG closed");
    } else {
        gate::fail("RNG closed", "o aleatório seguro não falha fechado ou ignora a entropia misturada");
    }

    // virtio-rng: duas leituras distintas e não nulas; o gerador global vira forte e entrega.
    let (mut e1, mut e2) = ([0_u8; 32], [0_u8; 32]);
    let got = virtio::entropy(&mut e1) && virtio::entropy(&mut e2);
    if got && e1 != e2 && e1 != [0; 32] {
        rng::mix(&e1);
        let mut out = [0_u8; 32];
        if rng::is_strong() && rng::fill_secure(&mut out).is_ok() && out != [0; 32] {
            gate::pass("RNG virtio");
        } else {
            gate::fail("RNG virtio", "o gerador global não ficou forte depois do virtio-rng");
        }
    } else {
        gate::fail("RNG virtio", "o virtio-rng não entregou entropia distinta (dispositivo ausente?)");
    }
}
