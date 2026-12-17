//! `sora:app/pkg` (I4b, ADR-037) na Linux Edition: o mesmo repositório do Core
//! (`sora_pkg::store::Repo`), gravando em `<pkg_dir>/apps/<nome>/` (padrão: `…/soraos/pkg`).
//! Os apps instalados entram em `apps_dirs`, então `proc.run`/`spawn` já os encontram.
//!
//! Chaves de editor confiáveis: `<pkg_dir>/etc/pkg-keys` (uma por linha, 64 hex). Sem esse
//! arquivo, nenhuma assinatura vale (a Linux Edition não embute a chave da sysimg).

use std::path::{Path, PathBuf};

use sora_host_common::Capability;
use sora_pkg::store::{PkgFs, Repo, parse_keys};

use crate::AppState;
use crate::sora::app::pkg;

const IFACE: &str = "sora:app/pkg";

/// `<pasta pessoal>/../pkg`, ao lado da pasta pessoal padrão.
pub fn default_pkg_dir() -> PathBuf {
    let home = crate::default_home();
    home.parent().unwrap_or(&home).join("pkg")
}

/// Disco do repositório: `/data/apps/..` → `<raiz>/apps/..`, `/data/etc/..` → `<raiz>/etc/..`;
/// `/sys/apps/<nome>/..` procura nos diretórios de apps do sistema (só para recusar nomes em uso).
pub(crate) struct StdFs {
    root: PathBuf,
    sys_dirs: Vec<PathBuf>,
}

impl StdFs {
    fn map(&self, path: &str) -> Option<PathBuf> {
        let rest = path.strip_prefix("/data")?;
        let rest = rest.trim_start_matches('/');
        let p = self.root.join(rest);
        // Nomes já validados pelo repositório; defesa extra contra `..`.
        (!rest.split('/').any(|c| c == "..")).then_some(p)
    }
}

fn e(err: std::io::Error) -> String {
    err.to_string()
}

impl PkgFs for StdFs {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        if let Some(rest) = path.strip_prefix("/sys/apps/") {
            return self
                .sys_dirs
                .iter()
                .find_map(|d| std::fs::read(d.join(rest)).ok())
                .ok_or_else(|| "não existe".to_string());
        }
        std::fs::read(self.map(path).ok_or("caminho inválido")?).map_err(e)
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        std::fs::write(self.map(path).ok_or("caminho inválido")?, data).map_err(e)
    }
    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        std::fs::create_dir_all(self.map(path).ok_or("caminho inválido")?).map_err(e)
    }
    fn list_dirs(&self, dir: &str) -> Vec<String> {
        let Some(p) = self.map(dir) else { return Vec::new() };
        std::fs::read_dir(p)
            .map(|rd| {
                rd.filter_map(|x| x.ok())
                    .filter(|x| x.path().is_dir())
                    .filter_map(|x| x.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default()
    }
    fn remove_file(&mut self, path: &str) -> Result<(), String> {
        std::fs::remove_file(self.map(path).ok_or("caminho inválido")?).map_err(e)
    }
    fn remove_dir(&mut self, path: &str) -> Result<(), String> {
        std::fs::remove_dir(self.map(path).ok_or("caminho inválido")?).map_err(e)
    }
}

/// Repositório desta execução (o índice conferido vale entre chamadas).
pub(crate) type PkgRepo = Repo<StdFs>;

pub(crate) fn new_repo(root: &Path, sys_dirs: Vec<PathBuf>) -> PkgRepo {
    Repo::new(StdFs { root: root.to_path_buf(), sys_dirs }, keys(root))
}

fn keys(root: &Path) -> Vec<[u8; 32]> {
    std::fs::read_to_string(root.join("etc/pkg-keys")).map(|t| parse_keys(&t)).unwrap_or_default()
}

impl AppState {
    fn with_repo<R>(&mut self, f: impl FnOnce(&mut PkgRepo) -> R) -> R {
        let mut g = self.ctx.pkg.lock().unwrap_or_else(|p| p.into_inner());
        let root = self.ctx.pkg_dir.clone();
        g.set_keys(keys(&root));
        f(&mut g)
    }
}

impl crate::sora::app::power::Host for AppState {
    fn off(&mut self) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Power, "sora:app/power")?;
        // A Linux Edition roda como programa dentro de um Linux: quem desliga a máquina é o Linux.
        Ok(Err("a Linux Edition não desliga o computador: use o desligar do Linux".to_string()))
    }
}

impl pkg::Host for AppState {
    fn index(&mut self, data: Vec<u8>) -> wasmtime::Result<Result<String, String>> {
        self.require(Capability::Pkg, IFACE)?;
        Ok(self.with_repo(|r| r.index(&data)))
    }

    fn install(&mut self, name: String, data: Vec<u8>) -> wasmtime::Result<Result<String, String>> {
        self.require(Capability::Pkg, IFACE)?;
        Ok(self.with_repo(|r| r.install(&name, &data)))
    }

    fn installed(&mut self) -> wasmtime::Result<String> {
        self.require(Capability::Pkg, IFACE)?;
        Ok(self.with_repo(|r| r.list()))
    }

    fn remove(&mut self, name: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Pkg, IFACE)?;
        Ok(self.with_repo(|r| r.remove(&name)))
    }
}
