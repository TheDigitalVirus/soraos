//! Subconjunto de `wasi:filesystem` sobre a pasta pessoal (U0d, ADR-028), igual nas duas edições.
//!
//! Um diretório pré-aberto (`/data/home`, descriptor [`ROOT`]) aponta para a raiz da pasta pessoal
//! (`sora:app/fs`). `open-at` e os demais métodos recebem um descriptor de pasta e um caminho
//! **relativo**: `/` no começo ou `..` que sai da pasta é `not-permitted`. Descriptors, fluxos de
//! arquivo e fluxos de listagem dividem um só espaço de números (a partir de [`ROOT`]); os números
//! 1, 2 e 3 são dos fluxos padrão ([`crate::stdio`]) e nunca são reaproveitados aqui.
//!
//! Ler e gravar por deslocamento relê e regrava o arquivo (como `sora:app/handle`); nomes e
//! profundidade seguem [`crate::fs`]. Sem tempos de acesso/modificação (`stat` devolve `none`).
//! Não há links simbólicos, `link-at`, `set-times` nem `advise`: respondem `unsupported`.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::fs::{Fs, FsError, MAX_FILE};

/// Número do descriptor da pasta pessoal (o único pré-aberto).
pub const ROOT: u32 = 16;
/// Nome do pré-aberto como o app o vê.
pub const ROOT_NAME: &str = "/data/home";

// `wasi:filesystem/types.error-code`, na ordem do enum.
pub const ACCESS: u8 = 0;
pub const BAD_DESCRIPTOR: u8 = 3;
pub const EXIST: u8 = 7;
pub const FILE_TOO_LARGE: u8 = 8;
pub const INVALID: u8 = 12;
pub const IO: u8 = 13;
pub const IS_DIRECTORY: u8 = 14;
pub const NAME_TOO_LONG: u8 = 18;
pub const NO_ENTRY: u8 = 20;
pub const INSUFFICIENT_SPACE: u8 = 23;
pub const NOT_DIRECTORY: u8 = 24;
pub const NOT_EMPTY: u8 = 25;
pub const UNSUPPORTED: u8 = 27;
pub const NOT_PERMITTED: u8 = 31;

// `descriptor-type`.
pub const TYPE_DIRECTORY: u8 = 3;
pub const TYPE_REGULAR: u8 = 6;

// `descriptor-flags`.
pub const FLAG_READ: u32 = 1;
pub const FLAG_WRITE: u32 = 2;
// `open-flags`.
pub const O_CREATE: u32 = 1;
pub const O_DIRECTORY: u32 = 2;
pub const O_EXCLUSIVE: u32 = 4;
pub const O_TRUNCATE: u32 = 8;

/// `error-code` de um erro da pasta pessoal.
pub fn code_of(e: &FsError) -> u8 {
    match e {
        FsError::InvalidPath(_) => INVALID,
        FsError::NotFound(_) => NO_ENTRY,
        FsError::NotADirectory(_) => NOT_DIRECTORY,
        FsError::IsADirectory(_) => IS_DIRECTORY,
        FsError::AlreadyExists(_) => EXIST,
        FsError::NotEmpty(_) => NOT_EMPTY,
        FsError::TooLarge => FILE_TOO_LARGE,
        FsError::NoSpace => INSUFFICIENT_SPACE,
        FsError::Io(_) => IO,
        FsError::Message(m) if m.starts_with("não existe") => NO_ENTRY,
        FsError::Message(_) => IO,
    }
}

/// `descriptor-stat` sem tempos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub kind: u8,
    pub size: u64,
    /// Modificação em segundos Unix; 0 = desconhecida (a ABI devolve `none`).
    pub mtime: u64,
}

struct Desc {
    /// Caminho canônico dentro da pasta pessoal ("" = raiz).
    path: String,
    dir: bool,
    read: bool,
    write: bool,
}

struct InStream {
    path: String,
    off: u64,
}

struct OutStream {
    path: String,
    /// `None` = acrescentar no fim.
    off: Option<u64>,
}

/// O fim da leitura (`stream-error::closed`).
#[derive(Debug, PartialEq, Eq)]
pub struct Closed;

/// Tabela de recursos de arquivo de um app.
pub struct Files {
    next: u32,
    descs: BTreeMap<u32, Desc>,
    ins: BTreeMap<u32, InStream>,
    outs: BTreeMap<u32, OutStream>,
    dirs: BTreeMap<u32, (Vec<(u8, String)>, usize)>,
}

/// Quantos recursos de arquivo um app pode ter abertos.
pub const MAX_OPEN: usize = 256;

impl Default for Files {
    fn default() -> Self {
        let mut descs = BTreeMap::new();
        descs.insert(
            ROOT,
            Desc {
                path: String::new(),
                dir: true,
                read: true,
                write: true,
            },
        );
        Self {
            next: ROOT + 1,
            descs,
            ins: BTreeMap::new(),
            outs: BTreeMap::new(),
            dirs: BTreeMap::new(),
        }
    }
}

/// Junta `rel` (relativo, sem `/` inicial) a `base` resolvendo `.` e `..`.
fn join(base: &str, rel: &str) -> Result<String, u8> {
    if rel.starts_with('/') {
        return Err(NOT_PERMITTED);
    }
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for p in rel.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or(NOT_PERMITTED)?;
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl Files {
    /// Muda o diretório de trabalho: o pré-aberto (`ROOT`) passa a apontar para `cwd` (relativo à
    /// raiz da pasta pessoal), então caminhos relativos a ele partem de lá.
    pub fn set_cwd(&mut self, cwd: &str) {
        if let Some(d) = self.descs.get_mut(&ROOT) {
            d.path = cwd.trim_matches('/').to_string();
        }
    }

    fn total(&self) -> usize {
        self.descs.len() + self.ins.len() + self.outs.len() + self.dirs.len()
    }

    fn alloc(&mut self) -> Result<u32, u8> {
        if self.total() >= MAX_OPEN {
            return Err(INSUFFICIENT_SPACE);
        }
        self.next += 1;
        Ok(self.next - 1)
    }

    fn dir_path(&self, id: u32) -> Result<&str, u8> {
        let d = self.descs.get(&id).ok_or(BAD_DESCRIPTOR)?;
        if d.dir { Ok(&d.path) } else { Err(NOT_DIRECTORY) }
    }

    fn file(&self, id: u32) -> Result<&Desc, u8> {
        let d = self.descs.get(&id).ok_or(BAD_DESCRIPTOR)?;
        if d.dir { Err(IS_DIRECTORY) } else { Ok(d) }
    }

    /// `descriptor.get-type`.
    pub fn get_type(&self, id: u32) -> Result<u8, u8> {
        let d = self.descs.get(&id).ok_or(BAD_DESCRIPTOR)?;
        Ok(if d.dir { TYPE_DIRECTORY } else { TYPE_REGULAR })
    }

    /// `descriptor.get-flags` (só `read` e `write`).
    pub fn get_flags(&self, id: u32) -> Result<u32, u8> {
        let d = self.descs.get(&id).ok_or(BAD_DESCRIPTOR)?;
        Ok(u32::from(d.read) * FLAG_READ | u32::from(d.write) * FLAG_WRITE)
    }

    fn stat_path<F: Fs + ?Sized>(fs: &mut F, full: &str) -> Result<Stat, u8> {
        if full.is_empty() {
            return Ok(Stat { kind: TYPE_DIRECTORY, size: 0, mtime: 0 });
        }
        let (parent, name) = split(full);
        let list = fs.list(parent).map_err(|e| code_of(&e))?;
        let e = list.iter().find(|e| e.name == name).ok_or(NO_ENTRY)?;
        Ok(Stat {
            kind: if e.is_dir { TYPE_DIRECTORY } else { TYPE_REGULAR },
            size: if e.is_dir { 0 } else { e.size },
            mtime: e.mtime,
        })
    }

    /// `descriptor.stat`.
    pub fn stat<F: Fs + ?Sized>(&self, fs: &mut F, id: u32) -> Result<Stat, u8> {
        let d = self.descs.get(&id).ok_or(BAD_DESCRIPTOR)?;
        Self::stat_path(fs, &d.path)
    }

    /// `descriptor.stat-at`.
    pub fn stat_at<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, path: &str) -> Result<Stat, u8> {
        let full = join(self.dir_path(id)?, path)?;
        Self::stat_path(fs, &full)
    }

    /// `descriptor.open-at`.
    pub fn open_at<F: Fs + ?Sized>(
        &mut self,
        fs: &mut F,
        id: u32,
        path: &str,
        oflags: u32,
        dflags: u32,
    ) -> Result<u32, u8> {
        let full = join(self.dir_path(id)?, path)?;
        let want_dir = oflags & O_DIRECTORY != 0;
        let (dir, size_known) = match Self::stat_path(fs, &full) {
            Ok(st) => {
                if oflags & O_CREATE != 0 && oflags & O_EXCLUSIVE != 0 {
                    return Err(EXIST);
                }
                let is_dir = st.kind == TYPE_DIRECTORY;
                if want_dir && !is_dir {
                    return Err(NOT_DIRECTORY);
                }
                if is_dir && dflags & FLAG_WRITE != 0 {
                    return Err(IS_DIRECTORY);
                }
                (is_dir, true)
            }
            Err(NO_ENTRY) if oflags & O_CREATE != 0 => {
                if want_dir {
                    return Err(INVALID);
                }
                fs.write(&full, &[]).map_err(|e| code_of(&e))?;
                (false, false)
            }
            Err(e) => return Err(e),
        };
        if !dir && oflags & O_TRUNCATE != 0 && size_known {
            if dflags & FLAG_WRITE == 0 {
                return Err(INVALID);
            }
            fs.write(&full, &[]).map_err(|e| code_of(&e))?;
        }
        let nid = self.alloc()?;
        self.descs.insert(
            nid,
            Desc {
                path: full,
                dir,
                read: dflags & FLAG_READ != 0 || dflags & FLAG_WRITE == 0,
                write: dflags & FLAG_WRITE != 0,
            },
        );
        Ok(nid)
    }

    /// `descriptor.read-directory`: um fluxo com a listagem de agora.
    pub fn read_directory<F: Fs + ?Sized>(&mut self, fs: &mut F, id: u32) -> Result<u32, u8> {
        let path = self.dir_path(id)?.to_string();
        let list = fs.list(&path).map_err(|e| code_of(&e))?;
        let entries = list
            .into_iter()
            .map(|e| (if e.is_dir { TYPE_DIRECTORY } else { TYPE_REGULAR }, e.name))
            .collect();
        let nid = self.alloc()?;
        self.dirs.insert(nid, (entries, 0));
        Ok(nid)
    }

    /// `directory-entry-stream.read-directory-entry`.
    pub fn next_entry(&mut self, ds: u32) -> Result<Option<(u8, String)>, u8> {
        let (entries, i) = self.dirs.get_mut(&ds).ok_or(BAD_DESCRIPTOR)?;
        let e = entries.get(*i).cloned();
        if e.is_some() {
            *i += 1;
        }
        Ok(e)
    }

    /// `descriptor.create-directory-at`.
    pub fn create_directory_at<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, path: &str) -> Result<(), u8> {
        let full = join(self.dir_path(id)?, path)?;
        if full.is_empty() {
            return Err(EXIST);
        }
        fs.mkdir(&full).map_err(|e| code_of(&e))
    }

    /// `descriptor.remove-directory-at`.
    pub fn remove_directory_at<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, path: &str) -> Result<(), u8> {
        let full = join(self.dir_path(id)?, path)?;
        match Self::stat_path(fs, &full)?.kind {
            TYPE_DIRECTORY if !full.is_empty() => fs.remove(&full).map_err(|e| code_of(&e)),
            TYPE_DIRECTORY => Err(NOT_PERMITTED),
            _ => Err(NOT_DIRECTORY),
        }
    }

    /// `descriptor.unlink-file-at`.
    pub fn unlink_file_at<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, path: &str) -> Result<(), u8> {
        let full = join(self.dir_path(id)?, path)?;
        match Self::stat_path(fs, &full)?.kind {
            TYPE_DIRECTORY => Err(IS_DIRECTORY),
            _ => fs.remove(&full).map_err(|e| code_of(&e)),
        }
    }

    /// `descriptor.rename-at`: arquivos e pastas (com o conteúdo); um arquivo de destino é substituído,
    /// uma pasta de destino dá `is-directory`.
    pub fn rename_at<F: Fs + ?Sized>(
        &self,
        fs: &mut F,
        id: u32,
        old: &str,
        new_id: u32,
        new: &str,
    ) -> Result<(), u8> {
        let from = join(self.dir_path(id)?, old)?;
        let to = join(self.dir_path(new_id)?, new)?;
        let src = Self::stat_path(fs, &from)?;
        if from == to {
            return Ok(());
        }
        if let Ok(st) = Self::stat_path(fs, &to) {
            if st.kind == TYPE_DIRECTORY {
                return Err(IS_DIRECTORY);
            }
            if src.kind == TYPE_DIRECTORY {
                return Err(NOT_DIRECTORY);
            }
        }
        fs.rename(&from, &to).map_err(|e| code_of(&e))
    }

    fn read_at<F: Fs + ?Sized>(fs: &mut F, path: &str, off: u64, len: u64) -> Result<(Vec<u8>, bool), u8> {
        let data = fs.read(path).map_err(|e| code_of(&e))?;
        let start = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        let end = start.saturating_add(usize::try_from(len).unwrap_or(usize::MAX)).min(data.len());
        Ok((data[start..end].to_vec(), end >= data.len()))
    }

    fn write_at<F: Fs + ?Sized>(fs: &mut F, path: &str, off: Option<u64>, buf: &[u8]) -> Result<u64, u8> {
        let mut data = fs.read(path).map_err(|e| code_of(&e))?;
        let start = match off {
            Some(o) => usize::try_from(o).map_err(|_| FILE_TOO_LARGE)?,
            None => data.len(),
        };
        let end = start.checked_add(buf.len()).filter(|&e| e <= MAX_FILE).ok_or(FILE_TOO_LARGE)?;
        if data.len() < end {
            data.resize(end, 0);
        }
        data[start..end].copy_from_slice(buf);
        fs.write(path, &data).map_err(|e| code_of(&e))?;
        Ok(buf.len() as u64)
    }

    /// `descriptor.read`: bytes e se chegou ao fim do arquivo.
    pub fn read<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, len: u64, off: u64) -> Result<(Vec<u8>, bool), u8> {
        let d = self.file(id)?;
        if !d.read {
            return Err(BAD_DESCRIPTOR);
        }
        Self::read_at(fs, &d.path, off, len)
    }

    /// `descriptor.write`.
    pub fn write<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, buf: &[u8], off: u64) -> Result<u64, u8> {
        let d = self.file(id)?;
        if !d.write {
            return Err(BAD_DESCRIPTOR);
        }
        Self::write_at(fs, &d.path, Some(off), buf)
    }

    /// `descriptor.set-size`.
    pub fn set_size<F: Fs + ?Sized>(&self, fs: &mut F, id: u32, size: u64) -> Result<(), u8> {
        let d = self.file(id)?;
        if !d.write {
            return Err(BAD_DESCRIPTOR);
        }
        let size = usize::try_from(size).ok().filter(|&s| s <= MAX_FILE).ok_or(FILE_TOO_LARGE)?;
        let mut data = fs.read(&d.path).map_err(|e| code_of(&e))?;
        data.resize(size, 0);
        fs.write(&d.path, &data).map_err(|e| code_of(&e))
    }

    /// `descriptor.read-via-stream`.
    pub fn read_via_stream(&mut self, id: u32, off: u64) -> Result<u32, u8> {
        let d = self.file(id)?;
        if !d.read {
            return Err(BAD_DESCRIPTOR);
        }
        let path = d.path.clone();
        let nid = self.alloc()?;
        self.ins.insert(nid, InStream { path, off });
        Ok(nid)
    }

    /// `descriptor.write-via-stream` (`Some(off)`) e `append-via-stream` (`None`).
    pub fn write_via_stream(&mut self, id: u32, off: Option<u64>) -> Result<u32, u8> {
        let d = self.file(id)?;
        if !d.write {
            return Err(BAD_DESCRIPTOR);
        }
        let path = d.path.clone();
        let nid = self.alloc()?;
        self.outs.insert(nid, OutStream { path, off });
        Ok(nid)
    }

    /// É um fluxo de leitura de arquivo?
    pub fn is_in(&self, sid: u32) -> bool {
        self.ins.contains_key(&sid)
    }

    /// É um fluxo de escrita de arquivo?
    pub fn is_out(&self, sid: u32) -> bool {
        self.outs.contains_key(&sid)
    }

    /// Lê até `len` bytes do fluxo; `Err(Closed)` no fim do arquivo (ou erro de leitura).
    pub fn stream_read<F: Fs + ?Sized>(&mut self, fs: &mut F, sid: u32, len: u64) -> Result<Vec<u8>, Closed> {
        let s = self.ins.get_mut(&sid).ok_or(Closed)?;
        let (data, _) = Self::read_at(fs, &s.path, s.off, len).map_err(|_| Closed)?;
        if data.is_empty() && len > 0 {
            return Err(Closed);
        }
        s.off += data.len() as u64;
        Ok(data)
    }

    /// Grava no fluxo; `Err(Closed)` se falhar.
    pub fn stream_write<F: Fs + ?Sized>(&mut self, fs: &mut F, sid: u32, buf: &[u8]) -> Result<(), Closed> {
        let s = self.outs.get_mut(&sid).ok_or(Closed)?;
        let n = Self::write_at(fs, &s.path, s.off, buf).map_err(|_| Closed)?;
        if let Some(o) = s.off.as_mut() {
            *o += n;
        }
        Ok(())
    }

    /// Solta um descriptor, fluxo de arquivo ou fluxo de listagem (a pasta pessoal fica).
    pub fn drop_resource(&mut self, id: u32) {
        if id == ROOT {
            return;
        }
        self.descs.remove(&id);
        self.ins.remove(&id);
        self.outs.remove(&id);
        self.dirs.remove(&id);
    }

    /// `descriptor.is-same-object`.
    pub fn same(&self, a: u32, b: u32) -> bool {
        matches!((self.descs.get(&a), self.descs.get(&b)), (Some(x), Some(y)) if x.path == y.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::MemFs;

    fn setup() -> (Files, MemFs) {
        (Files::default(), MemFs::default())
    }

    #[test]
    fn create_write_read_stat() {
        let (mut f, mut fs) = setup();
        let h = f.open_at(&mut fs, ROOT, "a.txt", O_CREATE, FLAG_WRITE | FLAG_READ).unwrap();
        assert_eq!(f.write(&mut fs, h, b"ola mundo", 0), Ok(9));
        assert_eq!(f.write(&mut fs, h, b"MU", 4), Ok(2));
        assert_eq!(f.read(&mut fs, h, 100, 0), Ok((b"ola MUndo".to_vec(), true)));
        assert_eq!(f.read(&mut fs, h, 3, 4), Ok((b"MUn".to_vec(), false)));
        let st = f.stat(&mut fs, h).unwrap();
        assert_eq!((st.kind, st.size), (TYPE_REGULAR, 9));
        assert!(st.mtime > 0);
        assert_eq!(f.stat_at(&mut fs, ROOT, "./a.txt").unwrap().size, 9);
        f.set_size(&mut fs, h, 3).unwrap();
        assert_eq!(f.read(&mut fs, h, 10, 0).unwrap().0, b"ola");
    }

    #[test]
    fn paths_stay_inside() {
        let (mut f, mut fs) = setup();
        assert_eq!(f.open_at(&mut fs, ROOT, "/etc", 0, FLAG_READ), Err(NOT_PERMITTED));
        assert_eq!(f.open_at(&mut fs, ROOT, "..", 0, FLAG_READ), Err(NOT_PERMITTED));
        f.create_directory_at(&mut fs, ROOT, "d").unwrap();
        let d = f.open_at(&mut fs, ROOT, "d", O_DIRECTORY, FLAG_READ).unwrap();
        assert_eq!(f.open_at(&mut fs, d, "../../x", 0, FLAG_READ), Err(NOT_PERMITTED));
        // `..` que volta para a raiz é válido.
        assert_eq!(f.stat_at(&mut fs, d, "..").unwrap().kind, TYPE_DIRECTORY);
        assert_eq!(f.open_at(&mut fs, ROOT, "nada", 0, FLAG_READ), Err(NO_ENTRY));
    }

    #[test]
    fn open_flags() {
        let (mut f, mut fs) = setup();
        let h = f.open_at(&mut fs, ROOT, "x", O_CREATE | O_EXCLUSIVE, FLAG_WRITE).unwrap();
        f.write(&mut fs, h, b"123", 0).unwrap();
        assert_eq!(f.open_at(&mut fs, ROOT, "x", O_CREATE | O_EXCLUSIVE, FLAG_WRITE), Err(EXIST));
        assert_eq!(f.open_at(&mut fs, ROOT, "x", O_DIRECTORY, FLAG_READ), Err(NOT_DIRECTORY));
        let t = f.open_at(&mut fs, ROOT, "x", O_TRUNCATE, FLAG_WRITE).unwrap();
        assert_eq!(f.stat(&mut fs, t).unwrap().size, 0);
        // Escrever num descriptor só de leitura.
        let r = f.open_at(&mut fs, ROOT, "x", 0, FLAG_READ).unwrap();
        assert_eq!(f.write(&mut fs, r, b"a", 0), Err(BAD_DESCRIPTOR));
        assert_eq!(f.open_at(&mut fs, ROOT, "", 0, FLAG_WRITE), Err(IS_DIRECTORY));
    }

    #[test]
    fn directories_and_removal() {
        let (mut f, mut fs) = setup();
        f.create_directory_at(&mut fs, ROOT, "d").unwrap();
        f.open_at(&mut fs, ROOT, "d/b", O_CREATE, FLAG_WRITE).unwrap();
        f.open_at(&mut fs, ROOT, "d/a", O_CREATE, FLAG_WRITE).unwrap();
        let d = f.open_at(&mut fs, ROOT, "d", 0, 0).unwrap();
        let ds = f.read_directory(&mut fs, d).unwrap();
        assert_eq!(f.next_entry(ds), Ok(Some((TYPE_REGULAR, "a".into()))));
        assert_eq!(f.next_entry(ds), Ok(Some((TYPE_REGULAR, "b".into()))));
        assert_eq!(f.next_entry(ds), Ok(None));
        assert_eq!(f.remove_directory_at(&mut fs, ROOT, "d"), Err(NOT_EMPTY));
        assert_eq!(f.unlink_file_at(&mut fs, ROOT, "d"), Err(IS_DIRECTORY));
        f.unlink_file_at(&mut fs, ROOT, "d/a").unwrap();
        f.unlink_file_at(&mut fs, ROOT, "d/b").unwrap();
        f.remove_directory_at(&mut fs, ROOT, "d").unwrap();
        assert_eq!(f.stat_at(&mut fs, ROOT, "d"), Err(NO_ENTRY));
        assert_eq!(f.remove_directory_at(&mut fs, ROOT, ""), Err(NOT_PERMITTED));
    }

    #[test]
    fn rename_files() {
        let (mut f, mut fs) = setup();
        let h = f.open_at(&mut fs, ROOT, "a", O_CREATE, FLAG_WRITE).unwrap();
        f.write(&mut fs, h, b"x", 0).unwrap();
        f.rename_at(&mut fs, ROOT, "a", ROOT, "b").unwrap();
        assert_eq!(f.stat_at(&mut fs, ROOT, "a"), Err(NO_ENTRY));
        assert_eq!(f.stat_at(&mut fs, ROOT, "b").unwrap().size, 1);
        assert!(f.stat_at(&mut fs, ROOT, "b").unwrap().mtime > 0, "o MemFs carimba as alterações");
        f.create_directory_at(&mut fs, ROOT, "d").unwrap();
        let h = f.open_at(&mut fs, ROOT, "d/f", O_CREATE, FLAG_WRITE).unwrap();
        f.write(&mut fs, h, b"yy", 0).unwrap();
        f.rename_at(&mut fs, ROOT, "d", ROOT, "e").unwrap();
        assert_eq!(f.stat_at(&mut fs, ROOT, "d"), Err(NO_ENTRY));
        assert_eq!(f.stat_at(&mut fs, ROOT, "e").unwrap().kind, TYPE_DIRECTORY);
        assert_eq!(f.stat_at(&mut fs, ROOT, "e/f").unwrap().size, 2);
        // pasta sobre arquivo e arquivo sobre pasta
        assert_eq!(f.rename_at(&mut fs, ROOT, "e", ROOT, "b"), Err(NOT_DIRECTORY));
        assert_eq!(f.rename_at(&mut fs, ROOT, "b", ROOT, "e"), Err(IS_DIRECTORY));
        assert_eq!(f.rename_at(&mut fs, ROOT, "nada", ROOT, "x"), Err(NO_ENTRY));
    }

    #[test]
    fn streams() {
        let (mut f, mut fs) = setup();
        let h = f.open_at(&mut fs, ROOT, "s", O_CREATE, FLAG_WRITE | FLAG_READ).unwrap();
        let w = f.write_via_stream(h, Some(0)).unwrap();
        f.stream_write(&mut fs, w, b"abc").unwrap();
        f.stream_write(&mut fs, w, b"def").unwrap();
        let a = f.write_via_stream(h, None).unwrap();
        f.stream_write(&mut fs, a, b"!").unwrap();
        let r = f.read_via_stream(h, 1).unwrap();
        assert_eq!(f.stream_read(&mut fs, r, 4), Ok(b"bcde".to_vec()));
        assert_eq!(f.stream_read(&mut fs, r, 4), Ok(b"f!".to_vec()));
        assert_eq!(f.stream_read(&mut fs, r, 4), Err(Closed));
        assert!(f.is_in(r) && f.is_out(w) && !f.is_in(w));
        f.drop_resource(r);
        assert!(!f.is_in(r));
        f.drop_resource(ROOT);
        assert_eq!(f.get_type(ROOT), Ok(TYPE_DIRECTORY), "a pasta pessoal não some");
    }
}
