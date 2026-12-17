//! Testes no host com um kernel simulado: conferem número, ordem dos argumentos e decodificação.

use std::cell::RefCell;
use std::string::String;
use std::vec::Vec;

use sora_abi::syscall::*;
use sora_abi::{err, wait};

pub mod mock {
    use super::*;

    type Kernel = Box<dyn FnMut(u64, [u64; 5]) -> i64>;

    std::thread_local! {
        static KERNEL: RefCell<Option<Kernel>> = const { RefCell::new(None) };
    }

    pub fn set(k: impl FnMut(u64, [u64; 5]) -> i64 + 'static) {
        KERNEL.with(|c| *c.borrow_mut() = Some(Box::new(k)));
    }

    pub fn call(n: u64, a: [u64; 5]) -> i64 {
        KERNEL.with(|c| c.borrow_mut().as_mut().map_or(err::ENOSYS, |k| k(n, a)))
    }

    /// Lê `len` bytes que a lib passou ao kernel.
    pub fn bytes(ptr: u64, len: u64) -> Vec<u8> {
        if len == 0 {
            return Vec::new();
        }
        // SAFETY: nos testes o ponteiro é de uma fatia viva da lib.
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) }.to_vec()
    }

    /// Escreve a resposta do "kernel" no buffer da lib.
    pub fn put(ptr: u64, data: &[u8]) {
        // SAFETY: o teste só escreve até o tamanho que a lib alocou.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len()) };
    }
}

use std::boxed::Box;
use std::rc::Rc;

/// Chamadas anotadas: número e argumentos.
type Calls = Rc<RefCell<Vec<(u64, [u64; 5])>>>;

/// Instala um kernel que anota as chamadas e delega a resposta a `f`.
fn record(mut f: impl FnMut(u64, [u64; 5]) -> i64 + 'static) -> Calls {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    mock::set(move |n, a| {
        l.borrow_mut().push((n, a));
        f(n, a)
    });
    log
}

fn numbers(log: &Calls) -> Vec<u64> {
    log.borrow().iter().map(|c| c.0).collect()
}

#[test]
fn erro_traz_codigo_e_mensagem() {
    record(|n, a| match n {
        SYS_LAST_ERROR => {
            mock::put(a[0], b"sem a capability");
            16
        }
        _ => err::EACCES,
    });
    let e = crate::input::grab().unwrap_err();
    assert_eq!(e.code, err::EACCES);
    assert_eq!(e.message, "sem a capability");
    assert_eq!(std::format!("{e}"), "sem a capability (erro -13)");
}

#[test]
fn handle_fecha_no_drop_e_into_raw_nao() {
    let log = record(|_, _| 7);
    drop(crate::handle::Handle::blob(16, 3).unwrap());
    assert_eq!(numbers(&log), [SYS_HANDLE_BLOB, SYS_HANDLE_CLOSE]);
    assert_eq!(log.borrow()[0].1, [16, 3, 0, 0, 0]);
    log.borrow_mut().clear();
    assert_eq!(crate::handle::Handle::from_raw(9).into_raw(), 9);
    assert!(log.borrow().is_empty());
}

#[test]
fn escrita_grande_em_handle_e_dividida() {
    let log = record(|_, _| 0);
    let h = crate::handle::Handle::from_raw(4);
    h.write_all_at(10, &std::vec![0u8; 64 * 1024 + 5]).unwrap();
    let w: Vec<(u64, u64)> = log.borrow().iter().map(|c| (c.1[1], c.1[3])).collect();
    assert_eq!(w, [(10, 65536), (65546, 5)]);
}

#[test]
fn canal_recebe_resposta_e_fecha() {
    let log = record(|n, a| match n {
        SYS_IPC_CHANNEL => (5 << 32) | 6,
        SYS_IPC_RECV if a[1] == 0 => err::IPC_NONE,
        SYS_IPC_RECV => 3,
        SYS_FS_REPLY => {
            mock::put(a[0], b"oi!");
            3
        }
        _ => 0,
    });
    {
        let (a, b) = crate::ipc::Channel::pair().unwrap();
        assert_eq!((a.raw(), b.raw()), (5, 6));
        assert_eq!(a.recv(0).unwrap(), crate::ipc::Received::Nothing);
        assert_eq!(a.recv(10).unwrap(), crate::ipc::Received::Data(b"oi!".to_vec()));
    }
    assert_eq!(numbers(&log).iter().filter(|&&n| n == SYS_IPC_CLOSE).count(), 2);
}

#[test]
fn spawn_codifica_nome_argumentos_e_pontas() {
    mock::set(|n, a| match n {
        SYS_PROC_SPAWN => {
            let all = sora_host_common::proc::decode_args(&mock::bytes(a[0], a[1])).unwrap();
            assert_eq!(all, ["ls", "-l"]);
            assert_eq!(mock::bytes(a[2], a[3] * 4), [8, 0, 0, 0]);
            assert_eq!(a[4], 1);
            42
        }
        SYS_PROC_WAIT => wait::RUNNING,
        _ => 0,
    });
    let c = crate::process::Child::spawn("ls", &[String::from("-l")], &[8], 1).unwrap();
    assert_eq!(c.id(), 42);
    assert_eq!(c.wait(0).unwrap(), crate::process::Status::Running);
}

#[test]
fn saida_sem_pipe_vai_para_o_terminal() {
    let log = record(|n, a| match n {
        SYS_STDIO_WRITE => err::STDIO_UNBOUND,
        SYS_TERM_WRITE => {
            assert_eq!(mock::bytes(a[0], a[1]), "olá 1\n".as_bytes());
            0
        }
        _ => 0,
    });
    crate::println!("olá {}", 1);
    assert_eq!(numbers(&log), [SYS_STDIO_WRITE, SYS_TERM_WRITE]);
}

#[test]
fn registro_longo_nao_parte_caracteres() {
    mock::set(|_, a| {
        let part = mock::bytes(a[0], a[1]);
        assert!(part.len() <= 1024);
        assert!(std::str::from_utf8(&part).is_ok());
        0
    });
    crate::io::log(&"é".repeat(2000));
}

#[test]
fn buffer_fixo_corta_no_limite_de_caractere() {
    let mut b = crate::io::FixedBuf::<4>::new();
    assert!(core::fmt::Write::write_str(&mut b, "abcé").is_err());
    assert_eq!(b.as_str(), "abc");
}

#[test]
fn evento_e_relogio_sao_little_endian() {
    let mut raw = [0u8; 20];
    for (i, v) in [2u32, 0, 30, -5i32 as u32, 9].iter().enumerate() {
        raw[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let e = crate::input::Event::decode(&raw);
    assert_eq!((e.kind, e.code, e.x, e.y), (2, 30, -5, 9));
    mock::set(|_, a| {
        let mut r = [0u8; 12];
        r[..8].copy_from_slice(&100u64.to_le_bytes());
        r[8..].copy_from_slice(&7u32.to_le_bytes());
        mock::put(a[0], &r);
        0
    });
    assert_eq!(crate::time::unix_time().unwrap(), core::time::Duration::new(100, 7));
}

#[test]
fn msg_vai_e_volta_e_recusa_truncada() {
    let mut e = crate::msg::Encoder::new();
    e.u8(1).u32(70000).str("sora").bool(true);
    let data = e.finish();
    let mut d = crate::msg::Decoder::new(&data);
    assert_eq!((d.u8().unwrap(), d.u32().unwrap()), (1, 70000));
    assert_eq!(d.str().unwrap(), "sora");
    assert!(d.bool().unwrap());
    assert_eq!(d.remaining(), 0);
    assert!(crate::msg::Decoder::new(&data[..3]).u32().is_err());
}
