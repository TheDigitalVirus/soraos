//! Regras de `sora:app/handle` (H1), iguais nas duas edições.
//!
//! Um handle de arquivo é um número `u32` por app (`época << 8 | índice + 1`) que leva os
//! **direitos** [`READ`], [`WRITE`] e [`DUP`]. `dup` só pode diminuir direitos e exige `DUP`; um
//! handle fechado nunca volta a valer (a época muda). O arquivo continua sendo o da pasta pessoal
//! (`sora:app/fs`): o caminho é validado na abertura e os handles guardam só a chave canônica.
//! O cheque de capability (`fs`) é de quem chama.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::fs::{Fs, FsError, MAX_FILE};

/// Pode ler.
pub const READ: u32 = 1;
/// Pode gravar.
pub const WRITE: u32 = 2;
/// Pode duplicar o handle.
pub const DUP: u32 = 4;
/// Todos os direitos que existem para apps.
pub const ALL: u32 = READ | WRITE | DUP;
/// Quantos handles um app pode ter abertos.
pub const MAX_OPEN: usize = 64;

struct Slot {
    epoch: u32,
    file: Option<(String, u32)>,
}

/// Tabela de handles de arquivo de um app.
#[derive(Default)]
pub struct FileHandles {
    slots: Vec<Slot>,
}

/// "Não existe": o `FsError::NotFound` direto ou a mesma mensagem vinda do kernel (`Message`).
fn not_found(e: &FsError) -> bool {
    match e {
        FsError::NotFound(_) => true,
        FsError::Message(m) => m.starts_with("não existe:"),
        _ => false,
    }
}

fn bad() -> String {
    "handle inválido".to_string()
}

fn denied(what: &str) -> String {
    alloc::format!("sem o direito de {what}")
}

impl FileHandles {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert(&mut self, path: String, rights: u32) -> Result<u32, String> {
        let index = match self.slots.iter().position(|s| s.file.is_none()) {
            Some(i) => i,
            None if self.slots.len() < MAX_OPEN => {
                self.slots.push(Slot {
                    epoch: 1,
                    file: None,
                });
                self.slots.len() - 1
            }
            None => return Err("handles demais abertos".to_string()),
        };
        let slot = &mut self.slots[index];
        slot.file = Some((path, rights));
        Ok(slot.epoch << 8 | (index as u32 + 1))
    }

    fn get(&self, h: u32) -> Result<(&str, u32), String> {
        let index = (h & 0xFF).checked_sub(1).ok_or_else(bad)? as usize;
        let slot = self.slots.get(index).ok_or_else(bad)?;
        match &slot.file {
            Some((p, r)) if slot.epoch == h >> 8 => Ok((p, *r)),
            _ => Err(bad()),
        }
    }

    /// Abre `path` com `rights`; com `create`, cria o arquivo vazio se não existir.
    pub fn open<F: Fs + ?Sized>(
        &mut self,
        fs: &mut F,
        path: &str,
        rights: u32,
        create: bool,
    ) -> Result<u32, String> {
        if rights == 0 || rights & !ALL != 0 {
            return Err("direitos inválidos".to_string());
        }
        match fs.read(path) {
            Ok(_) => {}
            Err(e) if create && not_found(&e) => fs.write(path, &[]).map_err(|e| e.to_string())?,
            Err(e) => return Err(e.to_string()),
        }
        self.insert(path.to_string(), rights)
    }

    /// Lê até `len` bytes a partir de `off` (menos, se o arquivo acabar antes).
    pub fn read<F: Fs + ?Sized>(
        &mut self,
        fs: &mut F,
        h: u32,
        off: u64,
        len: u32,
    ) -> Result<Vec<u8>, String> {
        let (path, rights) = self.get(h)?;
        if rights & READ == 0 {
            return Err(denied("leitura"));
        }
        let data = fs.read(path).map_err(|e| e.to_string())?;
        let start = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        let end = start.saturating_add(len as usize).min(data.len());
        Ok(data[start..end].to_vec())
    }

    /// Grava `data` a partir de `off`; além do fim, o arquivo cresce com zeros. Devolve quantos
    /// bytes gravou.
    pub fn write<F: Fs + ?Sized>(
        &mut self,
        fs: &mut F,
        h: u32,
        off: u64,
        data: &[u8],
    ) -> Result<u32, String> {
        let (path, rights) = self.get(h)?;
        if rights & WRITE == 0 {
            return Err(denied("gravação"));
        }
        let start = usize::try_from(off).map_err(|_| FsError::TooLarge.to_string())?;
        let end = start
            .checked_add(data.len())
            .filter(|&e| e <= MAX_FILE)
            .ok_or_else(|| FsError::TooLarge.to_string())?;
        let path = path.to_string();
        let mut file = fs.read(&path).unwrap_or_default();
        if file.len() < end {
            file.resize(end, 0);
        }
        file[start..end].copy_from_slice(data);
        fs.write(&path, &file).map_err(|e| e.to_string())?;
        Ok(data.len() as u32)
    }

    /// Tamanho atual do arquivo (não exige direito nenhum).
    pub fn size<F: Fs + ?Sized>(&mut self, fs: &mut F, h: u32) -> Result<u32, String> {
        let (path, _) = self.get(h)?;
        let n = fs.read(path).map_err(|e| e.to_string())?.len();
        Ok(n as u32)
    }

    /// Duplica `h` com os direitos `h & mask` (exige `DUP`; nunca aumenta).
    pub fn dup(&mut self, h: u32, mask: u32) -> Result<u32, String> {
        let (path, rights) = self.get(h)?;
        if rights & DUP == 0 {
            return Err(denied("duplicar"));
        }
        let new = rights & mask & ALL;
        if new == 0 {
            return Err("direitos inválidos".to_string());
        }
        let path = path.to_string();
        self.insert(path, new)
    }

    /// Fecha `h`; o número não volta a valer.
    pub fn close(&mut self, h: u32) -> Result<(), String> {
        self.get(h)?;
        let slot = &mut self.slots[(h & 0xFF) as usize - 1];
        slot.file = None;
        slot.epoch = (slot.epoch + 1) & 0xFF_FFFF;
        if slot.epoch == 0 {
            slot.epoch = 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::MemFs;

    fn fs() -> MemFs {
        let mut fs = MemFs::default();
        fs.write("a.txt", b"hello").unwrap();
        fs
    }

    #[test]
    fn read_write_and_sizes() {
        let (mut fs, mut t) = (fs(), FileHandles::new());
        let h = t.open(&mut fs, "a.txt", READ | WRITE, false).unwrap();
        assert_eq!(t.read(&mut fs, h, 1, 3).unwrap(), b"ell");
        assert_eq!(t.read(&mut fs, h, 3, 100).unwrap(), b"lo", "curto no fim");
        assert_eq!(t.read(&mut fs, h, 99, 4).unwrap(), b"", "além do fim");
        assert_eq!(t.write(&mut fs, h, 5, b"!!").unwrap(), 2);
        assert_eq!(t.write(&mut fs, h, 8, b"x").unwrap(), 1);
        assert_eq!(fs.read("a.txt").unwrap(), b"hello!!\0x");
        assert_eq!(t.size(&mut fs, h).unwrap(), 9);
        assert!(t.write(&mut fs, h, MAX_FILE as u64, b"x").is_err());
    }

    #[test]
    fn rights_and_dup_only_narrow() {
        let (mut fs, mut t) = (fs(), FileHandles::new());
        let all = t.open(&mut fs, "a.txt", ALL, false).unwrap();
        let ro = t.dup(all, READ | DUP).unwrap();
        assert!(t.write(&mut fs, ro, 0, b"x").is_err(), "sem WRITE");
        let again = t.dup(ro, ALL).unwrap(); // pede tudo, ganha só READ|DUP
        assert!(t.write(&mut fs, again, 0, b"x").is_err());
        let nodup = t.dup(ro, READ).unwrap();
        assert!(t.dup(nodup, READ).is_err(), "sem DUP");
        let wo = t.open(&mut fs, "a.txt", WRITE, false).unwrap();
        assert!(t.read(&mut fs, wo, 0, 1).is_err(), "sem READ");
        assert!(t.open(&mut fs, "a.txt", 0, false).is_err());
        assert!(t.open(&mut fs, "a.txt", 0x80 | READ, false).is_err());
        assert!(t.dup(all, 0).is_err(), "máscara sem direitos");
    }

    #[test]
    fn close_never_revives() {
        let (mut fs, mut t) = (fs(), FileHandles::new());
        let h = t.open(&mut fs, "a.txt", ALL, false).unwrap();
        t.close(h).unwrap();
        assert!(t.read(&mut fs, h, 0, 1).is_err());
        assert!(t.close(h).is_err());
        let h2 = t.open(&mut fs, "a.txt", ALL, false).unwrap();
        assert_ne!(h, h2);
        assert!(t.read(&mut fs, h, 0, 1).is_err(), "o número antigo continua morto");
        assert!(t.read(&mut fs, h2, 0, 1).is_ok());
        assert!(t.read(&mut fs, 0, 0, 1).is_err());
        assert!(t.read(&mut fs, u32::MAX, 0, 1).is_err());
    }

    #[test]
    fn open_rules() {
        let (mut fs, mut t) = (fs(), FileHandles::new());
        assert!(t.open(&mut fs, "nao.txt", READ, false).is_err());
        let h = t.open(&mut fs, "nao.txt", READ | WRITE, true).unwrap();
        assert_eq!(t.size(&mut fs, h).unwrap(), 0);
        assert!(t.open(&mut fs, "Grande.TXT", READ, true).is_err(), "nome inválido");
        fs.mkdir("d").unwrap();
        assert!(t.open(&mut fs, "d", READ, false).is_err(), "pasta");
        assert!(not_found(&FsError::Message("não existe: x".into())));
        assert!(!not_found(&FsError::Message("é uma pasta: x".into())));
        for _ in 0..MAX_OPEN - 1 {
            t.open(&mut fs, "a.txt", READ, false).unwrap();
        }
        assert!(t.open(&mut fs, "a.txt", READ, false).is_err(), "limite");
    }
}
