//! Controlador PS/2 (i8042) e teclado na porta 1.
//!
//! O handler de IRQ só enfileira scancodes (set 1, com tradução do 8042).
//! A decodificação em teclas/layouts entra junto com `sora:input` (ver
//! `docs/drivers.md`). Todos os laços de espera têm limite.

use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use crate::arch::port::{inb, outb};

const DATA: u16 = 0x60;
const STATUS_CMD: u16 = 0x64;
const SPINS: usize = 100_000;

fn wait_write() -> Result<(), &'static str> {
    for _ in 0..SPINS {
        // SAFETY: ler o status do 8042 não tem efeitos colaterais.
        if unsafe { inb(STATUS_CMD) } & 0b10 == 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("timeout esperando o 8042 aceitar dados")
}

fn wait_read() -> Result<(), &'static str> {
    for _ in 0..SPINS {
        // SAFETY: idem.
        if unsafe { inb(STATUS_CMD) } & 0b1 != 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("timeout esperando resposta do 8042")
}

fn command(cmd: u8) -> Result<(), &'static str> {
    wait_write()?;
    // SAFETY: comando documentado do 8042.
    unsafe { outb(STATUS_CMD, cmd) };
    Ok(())
}

fn write_data(byte: u8) -> Result<(), &'static str> {
    wait_write()?;
    // SAFETY: escrita na porta de dados após o 8042 sinalizar que aceita.
    unsafe { outb(DATA, byte) };
    Ok(())
}

fn read_data() -> Result<u8, &'static str> {
    wait_read()?;
    // SAFETY: há um byte disponível (bit 0 do status).
    Ok(unsafe { inb(DATA) })
}

fn flush() {
    for _ in 0..64 {
        // SAFETY: descarta bytes pendentes do buffer de saída.
        unsafe {
            if inb(STATUS_CMD) & 1 == 0 {
                break;
            }
            inb(DATA);
        }
    }
}

pub fn init() -> Result<(), &'static str> {
    command(0xAD)?; // desliga porta 1
    command(0xA7)?; // desliga porta 2
    flush();

    command(0x20)?;
    let mut config = read_data()?;
    config &= !0b11; // sem IRQs durante a configuração
    command(0x60)?;
    write_data(config)?;

    command(0xAA)?;
    if read_data()? != 0x55 {
        return Err("self-test do controlador falhou");
    }
    // Alguns controladores voltam ao estado padrão após o self-test.
    command(0x60)?;
    write_data(config)?;

    command(0xAB)?;
    if read_data()? != 0x00 {
        return Err("teste da porta 1 falhou");
    }

    command(0xAE)?; // liga porta 1
    config |= 0b1; // IRQ 1 ligada
    command(0x60)?;
    write_data(config)?;

    // Liga o envio de scancodes. Teclado ausente não é erro fatal.
    if write_data(0xF4).is_ok() && read_data().ok() != Some(0xFA) {
        crate::kprintln!("[ps2] teclado não confirmou 0xF4 (ausente?)");
    }
    flush();
    Ok(())
}

// --- Fila de scancodes (produtor: IRQ; consumidor: kernel) ------------------

const QUEUE: usize = 256;
static BUF: [AtomicU8; QUEUE] = [const { AtomicU8::new(0) }; QUEUE];
static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);

pub fn on_irq() {
    // SAFETY: a IRQ 1 indica que há um byte de dados do teclado.
    let code = unsafe { inb(DATA) };
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % QUEUE;
    if next != TAIL.load(Ordering::Acquire) {
        BUF[head].store(code, Ordering::Relaxed);
        HEAD.store(next, Ordering::Release);
    } // fila cheia: descarta
}

/// Próximo scancode recebido, se houver.
#[allow(dead_code)] // consumido a partir da fase C6 (sora:input)
pub fn read_scancode() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let code = BUF[tail].load(Ordering::Relaxed);
    TAIL.store((tail + 1) % QUEUE, Ordering::Release);
    Some(code)
}
