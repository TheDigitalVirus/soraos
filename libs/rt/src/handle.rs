//! Handles do kernel (autoridade com direitos) e mapeamentos de memória compartilhada.

use sora_abi::OPEN_CREATE;
use sora_abi::limits::HANDLE_IO_MAX;
use sora_abi::syscall::*;

use crate::error::{Result, check};
use crate::sys::syscall;

/// Um handle deste processo; fechado no drop.
#[derive(Debug)]
pub struct Handle(u64);

fn call(n: u64, a: [u64; 5]) -> Result<u64> {
    // SAFETY: usado só com argumentos numéricos ou ponteiros de fatias vivas, com o tamanho certo.
    check(unsafe { syscall(n, a) })
}

impl Handle {
    /// Assume a posse de um handle cru.
    pub fn from_raw(raw: u64) -> Handle {
        Handle(raw)
    }

    /// O número do handle.
    pub fn raw(&self) -> u64 {
        self.0
    }

    /// Solta o handle sem fechar.
    pub fn into_raw(self) -> u64 {
        let raw = self.0;
        core::mem::forget(self);
        raw
    }

    /// Bytes em memória do kernel (até 1 MiB). `rights`: [`sora_abi::rights`].
    pub fn blob(size: usize, rights: u32) -> Result<Handle> {
        call(SYS_HANDLE_BLOB, [size as u64, rights as u64, 0, 0, 0]).map(Handle)
    }

    /// Memória compartilhada, zerada (até 64 MiB).
    pub fn shared(size: usize, rights: u32) -> Result<Handle> {
        call(SYS_HANDLE_SHARED, [size as u64, rights as u64, 0, 0, 0]).map(Handle)
    }

    /// Abre um arquivo da pasta pessoal; `create` cria se não existir.
    pub fn open(path: &str, rights: u32, create: bool) -> Result<Handle> {
        let flags = rights as u64 | if create { OPEN_CREATE } else { 0 };
        call(SYS_HANDLE_OPEN, [path.as_ptr() as u64, path.len() as u64, flags, 0, 0]).map(Handle)
    }

    /// Cópia com `direitos & mask`.
    pub fn duplicate(&self, mask: u32) -> Result<Handle> {
        call(SYS_HANDLE_DUP, [self.0, mask as u64, 0, 0, 0]).map(Handle)
    }

    /// `(espécie, direitos)`.
    pub fn info(&self) -> Result<(u32, u32)> {
        call(SYS_HANDLE_INFO, [self.0, 0, 0, 0, 0]).map(|v| ((v >> 32) as u32, v as u32))
    }

    /// Tamanho em bytes.
    pub fn size(&self) -> Result<u64> {
        call(SYS_HANDLE_SIZE, [self.0, 0, 0, 0, 0])
    }

    /// Lê a partir de `offset`; devolve quantos bytes vieram (no máximo 64 KiB por chamada).
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let len = buf.len().min(HANDLE_IO_MAX);
        call(SYS_HANDLE_READ, [self.0, offset, buf.as_mut_ptr() as u64, len as u64, 0]).map(|n| n as usize)
    }

    /// Grava `data` inteiro a partir de `offset`.
    pub fn write_all_at(&self, offset: u64, data: &[u8]) -> Result<()> {
        let mut at = offset;
        for part in data.chunks(HANDLE_IO_MAX) {
            call(SYS_HANDLE_WRITE, [self.0, at, part.as_ptr() as u64, part.len() as u64, 0])?;
            at += part.len() as u64;
        }
        Ok(())
    }

    /// Mapeia a memória compartilhada; o mapeamento vale enquanto o [`Mapping`] viver.
    pub fn map(&self, write: bool) -> Result<Mapping> {
        let len = self.size()? as usize;
        let prot = sora_abi::prot::READ | if write { sora_abi::prot::WRITE } else { 0 };
        let addr = call(SYS_HANDLE_MAP, [self.0, prot, 0, 0, 0])?;
        Ok(Mapping { addr: addr as usize as *mut u8, len, write })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = call(SYS_HANDLE_CLOSE, [self.0, 0, 0, 0, 0]);
    }
}

/// Memória compartilhada mapeada; desfeita no drop.
///
/// Outro processo pode escrever nela a qualquer momento, por isso o acesso é por ponteiro
/// (leituras e escritas voláteis) e não por fatia `&[u8]`.
#[derive(Debug)]
pub struct Mapping {
    addr: *mut u8,
    len: usize,
    write: bool,
}

impl Mapping {
    /// Início do mapeamento.
    pub fn as_ptr(&self) -> *const u8 {
        self.addr
    }

    /// Início, para escrita; `None` se foi mapeado só para leitura.
    pub fn as_mut_ptr(&mut self) -> Option<*mut u8> {
        self.write.then_some(self.addr)
    }

    /// Tamanho em bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Mapeamento vazio.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        let _ = call(SYS_HANDLE_UNMAP, [self.addr as u64, 0, 0, 0, 0]);
    }
}
