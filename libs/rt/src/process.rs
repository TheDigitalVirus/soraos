//! Ciclo de vida do processo e apps filhos.

use alloc::string::String;
use alloc::vec::Vec;

use sora_abi::syscall::*;
use sora_abi::wait;

use crate::error::{Error, Result, check};
use crate::sys::syscall;

/// Encerra o processo.
pub fn exit(code: i64) -> ! {
    loop {
        // SAFETY: `exit` só recebe um número; não retorna no alvo.
        unsafe { syscall(SYS_EXIT, [code as u64, 0, 0, 0, 0]) };
        core::hint::spin_loop();
    }
}

/// O que `main` pode devolver (ver [`crate::entry!`]).
pub trait Termination {
    /// Código de saída.
    fn code(self) -> i64;
}

impl Termination for () {
    fn code(self) -> i64 {
        0
    }
}

impl Termination for i64 {
    fn code(self) -> i64 {
        self
    }
}

impl<E: core::fmt::Debug> Termination for core::result::Result<(), E> {
    fn code(self) -> i64 {
        match self {
            Ok(()) => 0,
            Err(e) => {
                let mut line = crate::io::FixedBuf::<256>::new();
                let _ = core::fmt::Write::write_fmt(&mut line, format_args!("erro: {e:?}"));
                crate::io::log(line.as_str());
                1
            }
        }
    }
}

/// Id deste processo.
pub fn pid() -> u64 {
    // SAFETY: sem argumentos.
    unsafe { syscall(SYS_GETPID, [0; 5]) }.max(0) as u64
}

/// Cede a CPU.
pub fn yield_now() {
    // SAFETY: sem argumentos.
    unsafe { syscall(SYS_YIELD, [0; 5]) };
}

/// Entrada anexada pelo kernel ao criar o processo (vazia se não houver).
pub fn startup_input() -> Vec<u8> {
    // SAFETY: sem argumentos.
    let len = unsafe { syscall(SYS_INPUT_LEN, [0; 5]) }.max(0) as usize;
    let mut buf = alloc::vec![0u8; len];
    // SAFETY: o kernel escreve no máximo `buf.len()` bytes.
    let n = unsafe { syscall(SYS_INPUT_READ, [buf.as_mut_ptr() as u64, len as u64, 0, 0, 0]) };
    buf.truncate(n.max(0) as usize);
    buf
}

/// Estado de um filho.
#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    /// Ainda roda.
    Running,
    /// Terminou bem.
    Ok,
    /// Terminou com erro.
    Failed(Error),
}

/// Um app iniciado por este processo.
#[derive(Debug)]
pub struct Child(u32);

impl Child {
    /// Inicia o app `name`. `ends` são pontas de canal entregues ao filho; os bits de `stdio`
    /// ligam os fluxos padrão às primeiras delas.
    pub fn spawn(name: &str, args: &[String], ends: &[u32], stdio: u8) -> Result<Child> {
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(String::from(name));
        all.extend_from_slice(args);
        let blob = sora_host_common::proc::encode_args(&all);
        let raw: Vec<u8> = ends.iter().flat_map(|e| e.to_le_bytes()).collect();
        // SAFETY: os dois ponteiros são lidos pelo kernel dentro dos tamanhos informados.
        let r = unsafe {
            syscall(
                SYS_PROC_SPAWN,
                [blob.as_ptr() as u64, blob.len() as u64, raw.as_ptr() as u64, ends.len() as u64, stdio as u64],
            )
        };
        check(r).map(|id| Child(id as u32))
    }

    /// Id usado pelo kernel em `proc_wait`.
    pub fn id(&self) -> u32 {
        self.0
    }

    /// Espera até `timeout_ms` pelo fim do filho.
    pub fn wait(&self, timeout_ms: u32) -> Result<Status> {
        // SAFETY: só números.
        match unsafe { syscall(SYS_PROC_WAIT, [self.0 as u64, timeout_ms as u64, 0, 0, 0]) } {
            wait::OK => Ok(Status::Ok),
            wait::RUNNING => Ok(Status::Running),
            wait::FAILED => Ok(Status::Failed(Error::last(wait::FAILED))),
            r => Err(Error::last(r)),
        }
    }

    /// Encerra o filho.
    pub fn kill(&self) -> Result<()> {
        // SAFETY: só um número.
        check(unsafe { syscall(SYS_PROC_KILL, [self.0 as u64, 0, 0, 0, 0]) }).map(|_| ())
    }
}
