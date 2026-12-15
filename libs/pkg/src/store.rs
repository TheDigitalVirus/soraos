//! Repositório local de pacotes (I4b, ADR-037): confere o índice e os pacotes que o app `pkg`
//! baixou e os instala em `/data/apps/<nome>/`. Puro: o disco entra pelo trait [`PkgFs`], então o
//! Core e a Linux Edition usam exatamente o mesmo código, e os testes rodam no host.
//!
//! Quem baixa (`http://`, `https://`) é o app; **quem confia é este módulo**: o app só entrega bytes.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{Index, MAX_WASM, hex, is_newer, valid_name, verify_against, verify_index};
use sora_host_common::manifest::Manifest;

/// Raiz dos apps instalados.
pub const APPS_DIR: &str = "/data/apps";
/// Última `generation` vista de cada canal (anti-rollback do índice).
pub const STATE_FILE: &str = "/data/etc/pkg-state";
/// Teto de um pacote aceito (cabeçalho + manifesto + componente).
pub const MAX_PACKAGE: usize = crate::HEADER_LEN + crate::MAX_MANIFEST + MAX_WASM;

/// O disco, como o repositório precisa dele.
pub trait PkgFs {
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String>;
    /// Cria a pasta (sem erro se já existe).
    fn mkdir(&mut self, path: &str) -> Result<(), String>;
    /// Nomes (sem caminho) das pastas dentro de `dir`; vazio se `dir` não existe.
    fn list_dirs(&self, dir: &str) -> Vec<String>;
    fn remove_file(&mut self, path: &str) -> Result<(), String>;
    fn remove_dir(&mut self, path: &str) -> Result<(), String>;
    fn exists(&self, path: &str) -> bool {
        self.read(path).is_ok()
    }
}

/// Chaves de editor em texto: uma por linha, 64 hex; `#` começa comentário.
pub fn parse_keys(text: &str) -> Vec<[u8; 32]> {
    text.lines()
        .filter_map(|l| {
            let l = l.split('#').next().unwrap_or("").trim();
            crate::unhex(l)
        })
        .collect()
}

pub struct Repo<F: PkgFs> {
    pub fs: F,
    keys: Vec<[u8; 32]>,
    /// Último índice que passou na verificação.
    index: Option<Index>,
}

impl<F: PkgFs> Repo<F> {
    pub fn new(fs: F, keys: Vec<[u8; 32]>) -> Self {
        Self { fs, keys, index: None }
    }

    fn seen_generation(&self, channel: &str) -> u64 {
        let Ok(b) = self.fs.read(STATE_FILE) else { return 0 };
        let text = String::from_utf8_lossy(&b);
        text.lines()
            .filter_map(|l| {
                let (c, g) = l.split_once(' ')?;
                (c == channel).then(|| g.trim().parse::<u64>().ok()).flatten()
            })
            .max()
            .unwrap_or(0)
    }

    fn remember_generation(&mut self, channel: &str, generation: u64) {
        let old = self.fs.read(STATE_FILE).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let mut out: String = old.lines().filter(|l| l.split(' ').next() != Some(channel)).map(|l| format!("{l}\n")).collect();
        out.push_str(&format!("{channel} {generation}\n"));
        let _ = self.fs.mkdir("/data/etc");
        // Melhor esforço: sem disco gravável, o anti-rollback vale só até o desligamento.
        let _ = self.fs.write(STATE_FILE, out.as_bytes());
    }

    /// Troca as chaves de editor confiáveis (o host as relê do disco a cada pedido).
    pub fn set_keys(&mut self, keys: Vec<[u8; 32]>) {
        self.keys = keys;
    }

    /// Confere o índice baixado e o guarda para os `install` seguintes.
    /// Devolve `canal geração` e uma linha `nome versão tamanho sha256 arquivo` por pacote.
    pub fn index(&mut self, data: &[u8]) -> Result<String, String> {
        // Duas passadas: o canal só se sabe depois de ler o índice, e a geração mínima depende dele.
        let probe = verify_index(data, &self.keys, 0).map_err(|e| e.to_string())?;
        let min = self.seen_generation(&probe.channel);
        let idx = verify_index(data, &self.keys, min).map_err(|e| e.to_string())?;
        self.remember_generation(&idx.channel, idx.generation);
        let mut out = format!("{} {}\n", idx.channel, idx.generation);
        for e in &idx.entries {
            out.push_str(&format!("{} {} {} {} {}\n", e.name, e.version, e.size, hex(&e.sha256), e.file));
        }
        self.index = Some(idx);
        Ok(out)
    }

    fn manifest_of(&self, name: &str) -> Option<Manifest> {
        let b = self.fs.read(&format!("{APPS_DIR}/{name}/app.toml")).ok()?;
        Manifest::parse(core::str::from_utf8(&b).ok()?).ok()
    }

    /// Instala `name` a partir dos bytes do `.sorapkg` baixado; devolve `nome versão`.
    pub fn install(&mut self, name: &str, data: &[u8]) -> Result<String, String> {
        if !valid_name(name) {
            return Err(crate::Error::BadName.to_string());
        }
        let idx = self.index.as_ref().ok_or("baixe o índice antes (pkg update)")?;
        let entry = idx.find(name).ok_or_else(|| format!("o índice não tem o pacote {name}"))?.clone();
        if data.len() > MAX_PACKAGE {
            return Err("pacote grande demais".into());
        }
        let v = verify_against(data, &entry, &self.keys).map_err(|e| e.to_string())?;
        if self.fs.exists(&format!("/sys/apps/{name}/app.toml")) {
            return Err(format!("{name} é um app do sistema e não pode ser substituído"));
        }
        if let Some(old) = self.manifest_of(name)
            && !is_newer(&v.manifest.version, &old.version)
        {
            return Err(format!("{name} {} já está instalado (a versão do pacote é {})", old.version, v.manifest.version));
        }
        let dir = format!("{APPS_DIR}/{name}");
        let wrote = (|| {
            self.fs.mkdir("/data")?;
            self.fs.mkdir(APPS_DIR)?;
            self.fs.mkdir(&dir)?;
            // O app.toml por último: é ele que marca o app como instalado.
            self.fs.write(&format!("{dir}/{name}.wasm"), v.wasm)?;
            self.fs.write(&format!("{dir}/app.toml"), v.manifest_text.as_bytes())
        })();
        if let Err(e) = wrote {
            let _ = self.fs.remove_file(&format!("{dir}/app.toml"));
            let _ = self.fs.remove_file(&format!("{dir}/{name}.wasm"));
            let _ = self.fs.remove_dir(&dir);
            return Err(format!("não consegui gravar o pacote: {e}"));
        }
        Ok(format!("{} {}", v.manifest.name, v.manifest.version))
    }

    /// Pacotes instalados, uma linha `nome versão` cada, em ordem.
    pub fn list(&self) -> String {
        let mut names = self.fs.list_dirs(APPS_DIR);
        names.sort();
        names
            .iter()
            .filter_map(|n| self.manifest_of(n).map(|m| format!("{} {}\n", m.name, m.version)))
            .collect()
    }

    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        if !valid_name(name) {
            return Err(crate::Error::BadName.to_string());
        }
        if self.manifest_of(name).is_none() {
            return Err(format!("{name} não está instalado"));
        }
        let dir = format!("{APPS_DIR}/{name}");
        // O app.toml primeiro: a partir daí o app já não conta como instalado.
        self.fs.remove_file(&format!("{dir}/app.toml"))?;
        let _ = self.fs.remove_file(&format!("{dir}/{name}.wasm"));
        self.fs.remove_dir(&dir)
    }
}

#[cfg(all(test, feature = "sign"))]
mod tests {
    use super::*;
    use crate::{build, build_index, public_key};
    use alloc::collections::BTreeMap;

    #[derive(Default)]
    struct Mem {
        files: BTreeMap<String, Vec<u8>>,
        dirs: Vec<String>,
        fail_write: bool,
    }
    impl PkgFs for Mem {
        fn read(&self, p: &str) -> Result<Vec<u8>, String> {
            self.files.get(p).cloned().ok_or_else(|| "não existe".to_string())
        }
        fn write(&mut self, p: &str, d: &[u8]) -> Result<(), String> {
            if self.fail_write && p.ends_with("app.toml") {
                return Err("disco cheio".into());
            }
            self.files.insert(p.into(), d.to_vec());
            Ok(())
        }
        fn mkdir(&mut self, p: &str) -> Result<(), String> {
            if !self.dirs.iter().any(|d| d == p) {
                self.dirs.push(p.into());
            }
            Ok(())
        }
        fn list_dirs(&self, dir: &str) -> Vec<String> {
            let pre = format!("{dir}/");
            self.dirs.iter().filter_map(|d| d.strip_prefix(&pre)).filter(|r| !r.contains('/')).map(String::from).collect()
        }
        fn remove_file(&mut self, p: &str) -> Result<(), String> {
            self.files.remove(p).map(|_| ()).ok_or_else(|| "não existe".into())
        }
        fn remove_dir(&mut self, p: &str) -> Result<(), String> {
            self.dirs.retain(|d| d != p);
            Ok(())
        }
    }

    const SEED: [u8; 32] = [3; 32];
    fn toml(name: &str, ver: &str) -> String {
        format!("name = \"{name}\"\nversion = \"{ver}\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n")
    }
    const WASM: &[u8] = b"\0asm\x0d\0\x01\0 corpo";
    fn repo() -> Repo<Mem> {
        Repo::new(Mem::default(), alloc::vec![public_key(&SEED)])
    }
    fn setup(gen_: u64, pkgs: &[(&str, &str)]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let built: Vec<Vec<u8>> = pkgs.iter().map(|(n, v)| build(&toml(n, v), WASM, &SEED)).collect();
        let files: Vec<String> = pkgs.iter().map(|(n, v)| format!("{n}-{v}.sorapkg")).collect();
        let list: Vec<(&str, &str, &str, &[u8])> =
            pkgs.iter().zip(&files).zip(&built).map(|(((n, v), f), b)| (*n, *v, f.as_str(), b.as_slice())).collect();
        (build_index("stable", gen_, &list, &SEED), built)
    }

    #[test]
    fn install_list_remove() {
        let (idx, pk) = setup(1, &[("btop", "1.0.0"), ("htop", "2.0")]);
        let mut r = repo();
        assert!(r.install("btop", &pk[0]).unwrap_err().contains("índice"));
        let text = r.index(&idx).unwrap();
        assert!(text.starts_with("stable 1\nbtop 1.0.0 "), "{text}");
        assert_eq!(r.install("btop", &pk[0]).unwrap(), "btop 1.0.0");
        assert_eq!(r.install("htop", &pk[1]).unwrap(), "htop 2.0");
        assert_eq!(r.list(), "btop 1.0.0\nhtop 2.0\n");
        assert!(r.fs.files.contains_key("/data/apps/btop/btop.wasm"));
        assert!(r.install("btop", &pk[0]).unwrap_err().contains("já está instalado"));
        r.remove("btop").unwrap();
        assert_eq!(r.list(), "htop 2.0\n");
        assert!(r.remove("btop").unwrap_err().contains("não está instalado"));
        assert!(r.remove("../x").is_err());
    }

    #[test]
    fn rejects_wrong_or_tampered_packages() {
        let (idx, pk) = setup(1, &[("btop", "1.0.0")]);
        let mut r = repo();
        r.index(&idx).unwrap();
        assert!(r.install("htop", &pk[0]).unwrap_err().contains("não tem"));
        let mut bad = pk[0].clone();
        let n = bad.len() - 1;
        bad[n] ^= 1;
        assert!(r.install("btop", &bad).is_err());
        // Assinado por outra chave, mesmo com o hash certo no índice: o índice teria que ser dele.
        let other = build(&toml("btop", "1.0.0"), WASM, &[4; 32]);
        assert!(r.install("btop", &other).is_err());
        assert!(r.list().is_empty() && !r.fs.files.keys().any(|k| k.starts_with(APPS_DIR)), "nada pode ter sido gravado");
    }

    #[test]
    fn upgrade_and_system_names() {
        let (i1, p1) = setup(1, &[("btop", "1.9.0")]);
        let (i2, p2) = setup(2, &[("btop", "1.10.0")]);
        let mut r = repo();
        r.index(&i1).unwrap();
        r.install("btop", &p1[0]).unwrap();
        r.index(&i2).unwrap();
        assert_eq!(r.install("btop", &p2[0]).unwrap(), "btop 1.10.0");
        assert_eq!(r.list(), "btop 1.10.0\n");
        // Nome de app do sistema.
        let (i3, p3) = setup(3, &[("shell", "1.0")]);
        r.fs.files.insert("/sys/apps/shell/app.toml".into(), b"x".to_vec());
        r.index(&i3).unwrap();
        assert!(r.install("shell", &p3[0]).unwrap_err().contains("do sistema"));
    }

    #[test]
    fn index_rollback_is_remembered() {
        let (i2, _) = setup(2, &[("btop", "1.0.0")]);
        let (i1, _) = setup(1, &[("btop", "1.0.0")]);
        let mut r = repo();
        r.index(&i2).unwrap();
        assert!(r.index(&i1).unwrap_err().contains("rollback"));
        // Novo `Repo` sobre o mesmo disco (reinício): o estado persiste.
        let fs = core::mem::take(&mut r.fs);
        let mut r2 = Repo::new(fs, alloc::vec![public_key(&SEED)]);
        assert!(r2.index(&i1).unwrap_err().contains("rollback"));
        assert!(r2.index(&i2).is_ok());
    }

    #[test]
    fn failed_write_leaves_nothing() {
        let (idx, pk) = setup(1, &[("btop", "1.0.0")]);
        let mut r = repo();
        r.index(&idx).unwrap();
        r.fs.fail_write = true;
        assert!(r.install("btop", &pk[0]).unwrap_err().contains("disco cheio"));
        assert!(!r.fs.files.keys().any(|k| k.starts_with(APPS_DIR)) && r.list().is_empty() && r.fs.dirs.iter().all(|d| !d.ends_with("/btop")));
    }

    #[test]
    fn keys_file() {
        let k = hex(&[0xab; 32]);
        let text = format!("# editores\n{k}  # eu\n\nlixo\n");
        assert_eq!(parse_keys(&text), alloc::vec![[0xab; 32]]);
    }
}
