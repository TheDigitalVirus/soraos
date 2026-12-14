//! `sora:app/term` e `sora:app/fs` (A2a) na Linux Edition.
//!
//! - term: escreve em stdout (e guarda em [`crate::RunOutcome::term_output`]);
//!   lê linhas de stdin, ou de uma lista fixa (testes).
//! - fs: pasta pessoal num diretório do Linux, com as regras de
//!   `host_common::fs` (nomes 8.3 minúsculos, nada fora da raiz).

use std::io::{BufRead, ErrorKind, Write};
use std::path::{Path, PathBuf};

use sora_host_common::Capability;
use sora_host_common::fs::{self as rules, Entry, Fs, FsError, MAX_FILE};
use sora_host_common::keys::{Key, KeyCode};

use crate::AppState;
use crate::sora::app::fs::{self as abi_fs, DirEntry};
use crate::sora::app::handle as abi_handle;
use crate::sora::app::term;

fn to_abi_key(k: Key) -> term::Key {
    use term::KeyCode as A;
    let code = match k.code {
        KeyCode::Char => A::Character,
        KeyCode::Enter => A::Enter,
        KeyCode::Backspace => A::Backspace,
        KeyCode::Delete => A::Delete,
        KeyCode::Tab => A::Tab,
        KeyCode::Escape => A::Escape,
        KeyCode::Up => A::Up,
        KeyCode::Down => A::Down,
        KeyCode::Left => A::Left,
        KeyCode::Right => A::Right,
        KeyCode::Home => A::Home,
        KeyCode::End => A::End,
        KeyCode::PageUp => A::PageUp,
        KeyCode::PageDown => A::PageDown,
    };
    term::Key {
        code,
        ch: k.ch,
        ctrl: k.ctrl,
    }
}

/// Uma tecla do terminal de verdade (modo cru só durante a leitura).
fn read_key_interactive() -> Option<Key> {
    use crossterm::event::{self, Event, KeyCode as C, KeyEventKind, KeyModifiers};
    crossterm::terminal::enable_raw_mode().ok()?;
    let key = loop {
        let Ok(ev) = event::read() else { break None };
        let Event::Key(k) = ev else { continue };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let special = |code| {
            Some(Key {
                code,
                ch: '\0',
                ctrl,
            })
        };
        let key = match k.code {
            C::Char(c) if ctrl => c
                .is_ascii_alphabetic()
                .then(|| Key::ctrl(c.to_ascii_lowercase())),
            C::Char(c) => Some(Key::char(c)),
            C::Enter => special(KeyCode::Enter),
            C::Backspace => special(KeyCode::Backspace),
            C::Delete => special(KeyCode::Delete),
            C::Tab => special(KeyCode::Tab),
            C::Esc => special(KeyCode::Escape),
            C::Up => special(KeyCode::Up),
            C::Down => special(KeyCode::Down),
            C::Left => special(KeyCode::Left),
            C::Right => special(KeyCode::Right),
            C::Home => special(KeyCode::Home),
            C::End => special(KeyCode::End),
            C::PageUp => special(KeyCode::PageUp),
            C::PageDown => special(KeyCode::PageDown),
            _ => None,
        };
        if key.is_some() {
            break key;
        }
    };
    let _ = crossterm::terminal::disable_raw_mode();
    key
}

/// Pasta pessoal padrão: `$SORA_HOME`; senão `$XDG_DATA_HOME/soraos/home`,
/// `~/.local/share/soraos/home` (Linux/macOS) ou `%LOCALAPPDATA%\soraos\home`
/// (Windows). Nunca a pasta atual.
pub fn default_home() -> PathBuf {
    if let Some(h) = std::env::var_os("SORA_HOME") {
        return h.into();
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| Path::new(&h).join("AppData/Local")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("soraos").join("home")
}

/// Pasta pessoal em disco.
pub struct DiskFs {
    pub root: PathBuf,
}

fn io_err(e: std::io::Error, path: &str) -> FsError {
    match e.kind() {
        ErrorKind::NotFound => FsError::NotFound(path.into()),
        ErrorKind::AlreadyExists => FsError::AlreadyExists(path.into()),
        ErrorKind::NotADirectory => FsError::NotADirectory(path.into()),
        ErrorKind::IsADirectory => FsError::IsADirectory(path.into()),
        ErrorKind::DirectoryNotEmpty => FsError::NotEmpty(path.into()),
        ErrorKind::StorageFull => FsError::NoSpace,
        _ => FsError::Io(e.to_string()),
    }
}

impl DiskFs {
    /// Caminho real + forma canônica. Confere cada pasta intermediária para
    /// dar os mesmos erros do Core (`não existe: a` antes de `a/b`).
    fn resolve(&self, path: &str) -> Result<(PathBuf, String, Vec<String>), FsError> {
        let parts = rules::parse(path)?;
        std::fs::create_dir_all(&self.root).map_err(|e| FsError::Io(e.to_string()))?;
        let mut real = self.root.clone();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                let prefix = rules::canonical(&parts[..i]);
                match std::fs::metadata(&real) {
                    Ok(m) if m.is_dir() => {}
                    Ok(_) => return Err(FsError::NotADirectory(prefix)),
                    Err(_) => return Err(FsError::NotFound(prefix)),
                }
            }
            real.push(p);
        }
        let owned = parts.iter().map(|s| s.to_string()).collect();
        Ok((real, rules::canonical(&parts), owned))
    }
}

impl Fs for DiskFs {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, FsError> {
        let (real, key, _) = self.resolve(path)?;
        let meta = std::fs::metadata(&real).map_err(|e| io_err(e, &key))?;
        if meta.is_dir() {
            return Err(FsError::IsADirectory(key));
        }
        if meta.len() > MAX_FILE as u64 {
            return Err(FsError::TooLarge);
        }
        std::fs::read(&real).map_err(|e| io_err(e, &key))
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let (real, key, parts) = self.resolve(path)?;
        if parts.is_empty() || real.is_dir() {
            return Err(FsError::IsADirectory(key));
        }
        if data.len() > MAX_FILE {
            return Err(FsError::TooLarge);
        }
        std::fs::write(&real, data).map_err(|e| io_err(e, &key))
    }

    fn list(&mut self, path: &str) -> Result<Vec<Entry>, FsError> {
        let (real, key, _) = self.resolve(path)?;
        let rd = std::fs::read_dir(&real).map_err(|e| io_err(e, &key))?;
        let mut out = Vec::new();
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            out.push(Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                mtime: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
            });
        }
        Ok(rules::tidy(out))
    }

    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        let (real, key, parts) = self.resolve(path)?;
        if parts.is_empty() {
            return Err(FsError::AlreadyExists(key));
        }
        std::fs::create_dir(&real).map_err(|e| io_err(e, &key))
    }

    fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let (real, key, parts) = self.resolve(path)?;
        if parts.is_empty() {
            return Err(FsError::InvalidPath(path.into()));
        }
        let meta = std::fs::metadata(&real).map_err(|e| io_err(e, &key))?;
        let r = if meta.is_dir() {
            std::fs::remove_dir(&real)
        } else {
            std::fs::remove_file(&real)
        };
        r.map_err(|e| io_err(e, &key))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let (rf, kf, pf) = self.resolve(from)?;
        let (rt, kt, pt) = self.resolve(to)?;
        if pf.is_empty() || pt.is_empty() {
            return Err(FsError::InvalidPath(from.into()));
        }
        let src = std::fs::metadata(&rf).map_err(|e| io_err(e, &kf))?;
        if kf == kt {
            return Ok(());
        }
        if src.is_dir() && kt.starts_with(&format!("{kf}/")) {
            return Err(FsError::InvalidPath(to.into()));
        }
        if let Ok(dst) = std::fs::metadata(&rt) {
            if dst.is_dir() {
                return Err(FsError::IsADirectory(kt));
            }
            if src.is_dir() {
                return Err(FsError::AlreadyExists(kt));
            }
        }
        std::fs::rename(&rf, &rt).map_err(|e| io_err(e, &kf))
    }
}

impl term::Host for AppState {
    fn write(&mut self, text: String) -> wasmtime::Result<()> {
        self.require(Capability::Term, "sora:app/term")?;
        if self.echo_term {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
        }
        self.term_output.push_str(&text);
        Ok(())
    }

    fn size(&mut self) -> wasmtime::Result<(u32, u32)> {
        self.require(Capability::Term, "sora:app/term")?;
        if self.term_input.is_none()
            && self.echo_term
            && let Ok((c, r)) = crossterm::terminal::size()
        {
            return Ok((u32::from(c), u32::from(r)));
        }
        Ok((80, 24))
    }

    fn read_key(&mut self) -> wasmtime::Result<Option<term::Key>> {
        self.require(Capability::Term, "sora:app/term")?;
        let key = match self.term_input.as_mut() {
            Some(script) => script.keys.pop_front(),
            None => read_key_interactive(),
        };
        Ok(key.map(to_abi_key))
    }

    fn read_line(&mut self) -> wasmtime::Result<Option<String>> {
        self.require(Capability::Term, "sora:app/term")?;
        if let Some(script) = self.term_input.as_mut() {
            return Ok(script.lines.pop_front());
        }
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => Ok(None),
            Ok(_) => {
                while line.ends_with('\n') || line.ends_with('\r') {
                    line.pop();
                }
                Ok(Some(line))
            }
        }
    }
}

impl AppState {
    /// Aplica o diretório de trabalho a um caminho dado pelo app.
    fn rpath(&self, path: &str) -> String {
        sora_host_common::fs::resolve(&self.cwd, path)
    }
}

impl abi_fs::Host for AppState {
    fn read(&mut self, path: String) -> wasmtime::Result<Result<Vec<u8>, String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(self.fs.read(&path).map_err(|e| e.to_string()))
    }

    fn write(&mut self, path: String, data: Vec<u8>) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(self.fs.write(&path, &data).map_err(|e| e.to_string()))
    }

    fn list_dir(&mut self, path: String) -> wasmtime::Result<Result<Vec<DirEntry>, String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(self
            .fs
            .list(&path)
            .map(|v| {
                v.into_iter()
                    .map(|e| DirEntry {
                        name: e.name,
                        is_dir: e.is_dir,
                        size: e.size,
                    })
                    .collect()
            })
            .map_err(|e| e.to_string()))
    }

    fn mkdir(&mut self, path: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(self.fs.mkdir(&path).map_err(|e| e.to_string()))
    }

    fn chdir(&mut self, path: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(match self.fs.list(&path) {
            Ok(_) => {
                self.wasi_files.set_cwd(&path);
                self.cwd = path;
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        })
    }

    fn getcwd(&mut self) -> wasmtime::Result<String> {
        self.require(Capability::Fs, "sora:app/fs")?;
        Ok(format!("/{}", self.cwd))
    }

    fn remove(&mut self, path: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Fs, "sora:app/fs")?;
        let path = self.rpath(&path);
        Ok(self.fs.remove(&path).map_err(|e| e.to_string()))
    }
}

impl abi_handle::Host for AppState {
    fn open(&mut self, path: String, rights: u32, create: bool) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        let path = self.rpath(&path);
        Ok(self.files.open(&mut self.fs, &path, rights, create))
    }

    fn read(&mut self, h: u32, offset: u64, len: u32) -> wasmtime::Result<Result<Vec<u8>, String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        Ok(self.files.read(&mut self.fs, h, offset, len))
    }

    fn write(&mut self, h: u32, offset: u64, data: Vec<u8>) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        Ok(self.files.write(&mut self.fs, h, offset, &data))
    }

    fn size(&mut self, h: u32) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        Ok(self.files.size(&mut self.fs, h))
    }

    fn dup(&mut self, h: u32, rights: u32) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        Ok(self.files.dup(h, rights))
    }

    fn close(&mut self, h: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Fs, "sora:app/handle")?;
        Ok(self.files.close(h))
    }
}
