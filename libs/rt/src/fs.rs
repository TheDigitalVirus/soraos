//! Arquivos da pasta pessoal (exige a capability `fs`). Para leitura e escrita por deslocamento,
//! use [`crate::handle::Handle::open`].

use alloc::string::String;
use alloc::vec::Vec;

use sora_abi::fs_op;
use sora_abi::syscall::{SYS_CWD_SET, SYS_FS};
pub use sora_host_common::fs::Entry;

use crate::error::{Error, Result, check};
use crate::io::take_reply;
use crate::sys::syscall;

fn op(op: u64, path: &str, data: &[u8]) -> Result<Vec<u8>> {
    // SAFETY: o kernel lê `path` e `data` dentro dos tamanhos informados.
    let r = unsafe {
        syscall(
            SYS_FS,
            [op, path.as_ptr() as u64, path.len() as u64, data.as_ptr() as u64, data.len() as u64],
        )
    };
    check(r).map(|n| take_reply(n as usize))
}

/// Conteúdo de um arquivo.
pub fn read(path: &str) -> Result<Vec<u8>> {
    op(fs_op::READ, path, &[])
}

/// Conteúdo como texto UTF-8.
pub fn read_to_string(path: &str) -> Result<String> {
    String::from_utf8(read(path)?).map_err(|_| Error::new(sora_abi::err::EINVAL, "o arquivo não é UTF-8"))
}

/// Cria ou substitui um arquivo.
pub fn write(path: &str, data: &[u8]) -> Result<()> {
    op(fs_op::WRITE, path, data).map(|_| ())
}

/// Lista uma pasta.
pub fn read_dir(path: &str) -> Result<Vec<Entry>> {
    let raw = op(fs_op::LIST, path, &[])?;
    sora_host_common::fs::decode_list(&raw)
        .ok_or_else(|| Error::new(sora_abi::err::EINVAL, "listagem inválida"))
}

/// Cria uma pasta.
pub fn create_dir(path: &str) -> Result<()> {
    op(fs_op::MKDIR, path, &[]).map(|_| ())
}

/// Apaga um arquivo ou pasta.
pub fn remove(path: &str) -> Result<()> {
    op(fs_op::REMOVE, path, &[]).map(|_| ())
}

/// Renomeia ou move.
pub fn rename(from: &str, to: &str) -> Result<()> {
    op(fs_op::RENAME, from, to.as_bytes()).map(|_| ())
}

/// Informa o diretório de trabalho ao kernel (os filhos herdam).
pub fn set_current_dir(path: &str) -> Result<()> {
    // SAFETY: o kernel lê `path.len()` bytes de `path`.
    check(unsafe { syscall(SYS_CWD_SET, [path.as_ptr() as u64, path.len() as u64, 0, 0, 0]) }).map(|_| ())
}
