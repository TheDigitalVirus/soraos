//! Handles com direitos (H1): referências a objetos do kernel, por processo.
//!
//! Um handle é um número opaco (`época << 32 | índice + 1`) que o processo recebe do kernel.
//! Cada handle leva um conjunto de **direitos**; `dup` só pode **diminuí-los** (e exige `DUP`),
//! então um processo nunca ganha poder que não recebeu. A época muda quando o espaço é
//! reaproveitado: um handle fechado nunca volta a valer. Os objetos são compartilhados (`Arc`):
//! duplicar um handle não copia o objeto.
//!
//! Objetos: `Blob` (memória do kernel, objeto de teste), `Shared` (páginas mapeáveis em vários
//! processos, G1 passo 4) e `File` (arquivo da pasta pessoal, H1
//! passo 2). Os canais de IPC viram objetos no passo 3.

use alloc::sync::Arc;
use alloc::vec::Vec;

use spin::Mutex;

/// Pode ler o objeto.
pub const READ: u32 = 1;
/// Pode gravar no objeto.
pub const WRITE: u32 = 2;
/// Pode duplicar o handle (com direitos iguais ou menores).
pub const DUP: u32 = 4;
/// Pode passar o handle a outro processo (usado pelo IPC, passo 3).
pub const TRANSFER: u32 = 8;
/// Todos os direitos que existem.
pub const ALL: u32 = READ | WRITE | DUP | TRANSFER;

/// Quantos handles um processo pode ter.
pub const MAX_HANDLES: usize = 256;
/// Tamanho máximo de um `Blob`.
pub const MAX_BLOB: usize = 1 << 20;
/// Tamanho máximo de um `Shared` (memória compartilhada mapeável).
pub const MAX_SHARED: usize = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Handle inexistente, fechado ou de outra época.
    BadHandle,
    /// O handle não tem o direito pedido.
    Denied,
    /// Argumento inválido (direitos fora do conjunto, tamanho, deslocamento).
    Invalid,
    /// Tabela cheia.
    Full,
    /// Falha do VFS.
    Io,
}

/// Espécie do objeto (vai nos 32 bits altos de `info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Blob = 1,
    File = 2,
    Shared = 3,
}

/// Objeto do kernel a que os handles se referem.
pub enum Object {
    /// Memória do kernel de tamanho fixo (objeto de teste dos direitos).
    Blob(Mutex<Vec<u8>>),
    /// Arquivo da pasta pessoal: caminho real no VFS, já validado e confinado na abertura.
    File(Mutex<alloc::string::String>),
    /// Memória compartilhada: frames próprios, mapeados por `handle_map` em quantos processos
    /// tiverem o handle. Os frames voltam ao sistema quando o último `Arc` (handles e mapeamentos)
    /// some.
    Shared(SharedMem),
}

/// Frames de um objeto `Shared` (zerados; endereços físicos).
pub struct SharedMem {
    frames: Vec<u64>,
}

impl SharedMem {
    pub fn pages(&self) -> usize {
        self.frames.len()
    }

    pub fn frames(&self) -> &[u64] {
        &self.frames
    }

    fn bytes(&self, page: usize) -> *mut u8 {
        crate::mm::phys_to_virt(self.frames[page]).as_mut_ptr::<u8>()
    }
}

impl Drop for SharedMem {
    fn drop(&mut self) {
        for &f in &self.frames {
            crate::process::free_frame_phys(f);
        }
    }
}

impl Object {
    pub fn blob(len: usize) -> Result<Arc<Object>, Error> {
        if len == 0 || len > MAX_BLOB {
            return Err(Error::Invalid);
        }
        Ok(Arc::new(Object::Blob(Mutex::new(alloc::vec![0; len]))))
    }

    /// Memória compartilhada de `len` bytes (arredondado a páginas), zerada.
    pub fn shared(len: usize) -> Result<Arc<Object>, Error> {
        if len == 0 || len > MAX_SHARED {
            return Err(Error::Invalid);
        }
        let mut mem = SharedMem { frames: Vec::new() };
        for _ in 0..len.div_ceil(4096) {
            // Se faltar memória no meio, o `Drop` devolve o que já foi pego.
            mem.frames
                .push(crate::process::alloc_frame_phys().map_err(|_| Error::Full)?);
        }
        Ok(Arc::new(Object::Shared(mem)))
    }

    pub fn kind(&self) -> Kind {
        match self {
            Object::Blob(_) => Kind::Blob,
            Object::File(_) => Kind::File,
            Object::Shared(_) => Kind::Shared,
        }
    }

    pub fn file(real: alloc::string::String) -> Arc<Object> {
        Arc::new(Object::File(Mutex::new(real)))
    }

    /// Tamanho em bytes.
    pub fn size(&self) -> Result<u64, Error> {
        match self {
            Object::Blob(b) => Ok(b.lock().len() as u64),
            Object::Shared(m) => Ok(m.pages() as u64 * 4096),
            Object::File(p) => {
                let real = p.lock().clone();
                crate::fs::vfs::read(&real)
                    .map(|d| d.len() as u64)
                    .map_err(|_| Error::Io)
            }
        }
    }

    pub fn read(&self, off: u64, len: usize) -> Result<Vec<u8>, Error> {
        match self {
            Object::Blob(b) => {
                let b = b.lock();
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let end = start.checked_add(len).ok_or(Error::Invalid)?;
                Ok(b.get(start..end).ok_or(Error::Invalid)?.to_vec())
            }
            Object::Shared(m) => {
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let end = start.checked_add(len).ok_or(Error::Invalid)?;
                if end > m.pages() * 4096 {
                    return Err(Error::Invalid);
                }
                let mut out = alloc::vec![0u8; len];
                for (i, b) in out.iter_mut().enumerate() {
                    let at = start + i;
                    // SAFETY: `at` está dentro do objeto; o frame é nosso e está mapeado pelo kernel.
                    *b = unsafe { m.bytes(at / 4096).add(at % 4096).read_volatile() };
                }
                Ok(out)
            }
            Object::File(p) => {
                let real = p.lock().clone();
                let data = crate::fs::vfs::read(&real).map_err(|_| Error::Io)?;
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let start = start.min(data.len());
                let end = start.saturating_add(len).min(data.len());
                Ok(data[start..end].to_vec())
            }
        }
    }

    pub fn write(&self, off: u64, data: &[u8]) -> Result<(), Error> {
        match self {
            Object::Blob(b) => {
                let mut b = b.lock();
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let end = start.checked_add(data.len()).ok_or(Error::Invalid)?;
                b.get_mut(start..end)
                    .ok_or(Error::Invalid)?
                    .copy_from_slice(data);
                Ok(())
            }
            Object::Shared(m) => {
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let end = start.checked_add(data.len()).ok_or(Error::Invalid)?;
                if end > m.pages() * 4096 {
                    return Err(Error::Invalid);
                }
                for (i, &b) in data.iter().enumerate() {
                    let at = start + i;
                    // SAFETY: como em `read`.
                    unsafe { m.bytes(at / 4096).add(at % 4096).write_volatile(b) };
                }
                Ok(())
            }
            Object::File(p) => {
                let real = p.lock().clone();
                let mut file = crate::fs::vfs::read(&real).unwrap_or_default();
                let start = usize::try_from(off).map_err(|_| Error::Invalid)?;
                let end = start.checked_add(data.len()).ok_or(Error::Invalid)?;
                if end > sora_host_common::fs::MAX_FILE {
                    return Err(Error::Invalid);
                }
                if file.len() < end {
                    file.resize(end, 0);
                }
                file[start..end].copy_from_slice(data);
                crate::fs::vfs::write(&real, &file).map_err(|_| Error::Io)
            }
        }
    }
}

struct Slot {
    epoch: u32,
    entry: Option<(Arc<Object>, u32)>,
}

/// Tabela de handles de um processo.
#[derive(Default)]
pub struct HandleTable {
    slots: Vec<Slot>,
}

fn pack(epoch: u32, index: usize) -> u64 {
    ((epoch as u64) << 32) | (index as u64 + 1)
}

impl HandleTable {
    pub const fn new() -> Self {
        HandleTable { slots: Vec::new() }
    }

    /// Cria um handle para `obj` com `rights`.
    pub fn insert(&mut self, obj: Arc<Object>, rights: u32) -> Result<u64, Error> {
        if rights & !ALL != 0 {
            return Err(Error::Invalid);
        }
        let index = match self.slots.iter().position(|s| s.entry.is_none()) {
            Some(i) => i,
            None if self.slots.len() < MAX_HANDLES => {
                self.slots.push(Slot { epoch: 1, entry: None });
                self.slots.len() - 1
            }
            None => return Err(Error::Full),
        };
        let slot = &mut self.slots[index];
        slot.entry = Some((obj, rights));
        Ok(pack(slot.epoch, index))
    }

    fn slot(&self, h: u64) -> Result<&Slot, Error> {
        let index = (h & 0xFFFF_FFFF).checked_sub(1).ok_or(Error::BadHandle)? as usize;
        let slot = self.slots.get(index).ok_or(Error::BadHandle)?;
        if slot.epoch as u64 != h >> 32 || slot.entry.is_none() {
            return Err(Error::BadHandle);
        }
        Ok(slot)
    }

    /// O objeto e os direitos de `h`, exigindo os direitos `need`.
    pub fn get(&self, h: u64, need: u32) -> Result<(Arc<Object>, u32), Error> {
        let (obj, rights) = self.slot(h)?.entry.as_ref().ok_or(Error::BadHandle)?;
        if rights & need != need {
            return Err(Error::Denied);
        }
        Ok((obj.clone(), *rights))
    }

    /// Duplica `h` com os direitos `h & mask` (exige `DUP`; nunca aumenta).
    pub fn dup(&mut self, h: u64, mask: u32) -> Result<u64, Error> {
        let (obj, rights) = self.get(h, DUP)?;
        self.insert(obj, rights & mask)
    }

    /// Fecha `h`; o número não volta a valer.
    pub fn close(&mut self, h: u64) -> Result<(), Error> {
        self.slot(h)?;
        let index = (h & 0xFFFF_FFFF) as usize - 1;
        let slot = &mut self.slots[index];
        slot.entry = None;
        slot.epoch = slot.epoch.wrapping_add(1) & 0x7FFF_FFFF;
        if slot.epoch == 0 {
            slot.epoch = 1;
        }
        Ok(())
    }

    /// Direitos e espécie de `h` (sem exigir direito nenhum).
    pub fn info(&self, h: u64) -> Result<(u32, Kind), Error> {
        let (obj, rights) = self.get(h, 0)?;
        Ok((rights, obj.kind()))
    }

    /// Tamanho do objeto de `h` (sem exigir direito).
    pub fn size(&self, h: u64) -> Result<u64, Error> {
        self.get(h, 0)?.0.size()
    }

    /// Lê `len` bytes de `h` a partir de `off` (exige `READ`).
    pub fn read(&self, h: u64, off: u64, len: usize) -> Result<Vec<u8>, Error> {
        self.get(h, READ)?.0.read(off, len)
    }

    /// Grava `data` em `h` a partir de `off` (exige `WRITE`).
    pub fn write(&self, h: u64, off: u64, data: &[u8]) -> Result<(), Error> {
        self.get(h, WRITE)?.0.write(off, data)
    }
}
