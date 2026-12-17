//! Manifesto de app (`app.toml`).
//!
//! Formato propositalmente pequeno (subconjunto de TOML, sem dependências),
//! para poder ser lido dentro do kernel:
//!
//! ```toml
//! name = "hello"
//! version = "0.1.0"
//! abi = "0.2.0"
//! capabilities = ["log"]
//! ```

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Permissões que um app pode pedir. Toda capability nova entra aqui
/// e na ABI ao mesmo tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// `sora:app/log`
    Log,
    /// `sora:app/surface`
    Gfx,
    /// `sora:app/input`
    Input,
    /// `sora:app/term`
    Term,
    /// `sora:app/fs` (pasta pessoal do usuário)
    Fs,
    /// `sora:app/proc` (iniciar outros apps)
    Proc,
    /// `sora:app/storage` (ler discos crus)
    Storage,
    /// `sora:app/ipc` (canais entre apps)
    Ipc,
    /// `sora:app/wm` (gerência de janelas: só o desktop shell)
    Wm,
    /// `sora:app/webgpu` (GPU: subconjunto do WebGPU com WGSL)
    Gpu,
    /// `sora:app/update` (atualizar o sistema: só o app `update`)
    Update,
    /// `sora:app/settings` (ler e alterar as preferências do usuário)
    Settings,
    /// Árvore do sistema (somente leitura), volumes e estatísticas (`sora:app/sysinfo`).
    Sysinfo,
    /// Rede (`sora:app/net`, ADR-032).
    Net,
    /// Encerrar qualquer app pelo pid (`proc.kill-pid`, I0): só o monitor e as ferramentas do sistema.
    ProcAdmin,
    /// Instalar e remover pacotes (`sora:app/pkg`, I4b): só o app `pkg`.
    Pkg,
    /// Gravar em discos crus (`storage.write`, I5c): só o instalador. Vale junto com `storage`.
    DiskWrite,
    /// Desligar o computador (`sora:app/power`, ADR-042): só o app `poweroff`.
    Power,
}

impl Capability {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "log" => Some(Self::Log),
            "gfx" => Some(Self::Gfx),
            "input" => Some(Self::Input),
            "term" => Some(Self::Term),
            "fs" => Some(Self::Fs),
            "proc" => Some(Self::Proc),
            "storage" => Some(Self::Storage),
            "ipc" => Some(Self::Ipc),
            "wm" => Some(Self::Wm),
            "gpu" => Some(Self::Gpu),
            "update" => Some(Self::Update),
            "settings" => Some(Self::Settings),
            "sysinfo" => Some(Self::Sysinfo),
            "net" => Some(Self::Net),
            "proc-admin" => Some(Self::ProcAdmin),
            "pkg" => Some(Self::Pkg),
            "disk-write" => Some(Self::DiskWrite),
            "power" => Some(Self::Power),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Gfx => "gfx",
            Self::Input => "input",
            Self::Term => "term",
            Self::Fs => "fs",
            Self::Proc => "proc",
            Self::Storage => "storage",
            Self::Ipc => "ipc",
            Self::Wm => "wm",
            Self::Gpu => "gpu",
            Self::Update => "update",
            Self::Settings => "settings",
            Self::Sysinfo => "sysinfo",
            Self::Net => "net",
            Self::ProcAdmin => "proc-admin",
            Self::Pkg => "pkg",
            Self::DiskWrite => "disk-write",
            Self::Power => "power",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub abi: String,
    pub capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    Syntax { line: usize },
    MissingField(&'static str),
    UnknownField { line: usize, field: String },
    UnknownCapability(String),
    IncompatibleAbi(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax { line } => write!(f, "erro de sintaxe na linha {line}"),
            Self::MissingField(k) => write!(f, "campo obrigatório ausente: {k}"),
            Self::UnknownField { line, field } => {
                write!(f, "campo desconhecido '{field}' na linha {line}")
            }
            Self::UnknownCapability(c) => write!(f, "capability desconhecida: {c}"),
            Self::IncompatibleAbi(v) => write!(
                f,
                "app pede ABI {v}, mas este host implementa {}",
                crate::ABI_VERSION
            ),
        }
    }
}

#[cfg(any(test, feature = "std"))]
impl std::error::Error for ManifestError {}

impl Manifest {
    pub fn parse(src: &str) -> Result<Self, ManifestError> {
        let mut name = None;
        let mut version = None;
        let mut abi = None;
        let mut capabilities = Vec::new();

        for (idx, raw) in src.lines().enumerate() {
            let line_no = idx + 1;
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or(ManifestError::Syntax { line: line_no })?;
            let key = key.trim();
            let value = value.trim();

            match key {
                "name" => name = Some(parse_string(value, line_no)?),
                "version" => version = Some(parse_string(value, line_no)?),
                "abi" => abi = Some(parse_string(value, line_no)?),
                "capabilities" => {
                    for item in parse_string_array(value, line_no)? {
                        let cap = Capability::parse(&item)
                            .ok_or(ManifestError::UnknownCapability(item))?;
                        if !capabilities.contains(&cap) {
                            capabilities.push(cap);
                        }
                    }
                }
                other => {
                    return Err(ManifestError::UnknownField {
                        line: line_no,
                        field: other.to_string(),
                    });
                }
            }
        }

        let manifest = Manifest {
            name: name.ok_or(ManifestError::MissingField("name"))?,
            version: version.ok_or(ManifestError::MissingField("version"))?,
            abi: abi.ok_or(ManifestError::MissingField("abi"))?,
            capabilities,
        };

        if !crate::abi_compatible(&manifest.abi) {
            return Err(ManifestError::IncompatibleAbi(manifest.abi));
        }
        Ok(manifest)
    }

    pub fn has(&self, cap: Capability) -> bool {
        self.capabilities.contains(&cap)
    }

    /// Serializa de volta para o formato de `app.toml` (`parse(to_toml())`
    /// devolve o mesmo manifesto).
    pub fn to_toml(&self) -> String {
        let caps: Vec<String> = self
            .capabilities
            .iter()
            .map(|c| alloc::format!("\"{}\"", c.as_str()))
            .collect();
        alloc::format!(
            "name = \"{}\"\nversion = \"{}\"\nabi = \"{}\"\ncapabilities = [{}]\n",
            self.name,
            self.version,
            self.abi,
            caps.join(", ")
        )
    }
}

fn strip_comment(line: &str) -> &str {
    // Simplificação: '#' dentro de strings não é suportado no manifesto.
    match line.find('#') {
        Some(i) => &line[..i],
        None => line,
    }
}

fn parse_string(v: &str, line: usize) -> Result<String, ManifestError> {
    let inner = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or(ManifestError::Syntax { line })?;
    if inner.contains('"') || inner.contains('\\') {
        return Err(ManifestError::Syntax { line });
    }
    Ok(inner.to_string())
}

fn parse_string_array(v: &str, line: usize) -> Result<Vec<String>, ManifestError> {
    let inner = v
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or(ManifestError::Syntax { line })?
        .trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    inner
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| parse_string(s, line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
        # manifesto de teste
        name = "hello"
        version = "0.1.0"
        abi = "0.2.0"
        capabilities = ["log"]
    "#;

    #[test]
    fn proc_admin_capability_roundtrips() {
        assert_eq!(Capability::parse("proc-admin"), Some(Capability::ProcAdmin));
        assert_eq!(Capability::ProcAdmin.as_str(), "proc-admin");
        assert_eq!(Capability::parse("pkg"), Some(Capability::Pkg));
        assert_eq!(Capability::Pkg.as_str(), "pkg");
        assert_eq!(Capability::parse("disk-write"), Some(Capability::DiskWrite));
        assert_eq!(Capability::DiskWrite.as_str(), "disk-write");
        assert_eq!(Capability::parse("power"), Some(Capability::Power));
        assert_eq!(Capability::Power.as_str(), "power");
        let m = Manifest::parse(
            "name = \"x\"\nversion = \"1\"\nabi = \"0.2.0\"\ncapabilities = [\"proc\", \"proc-admin\"]",
        )
        .unwrap();
        assert!(m.has(Capability::Proc) && m.has(Capability::ProcAdmin));
    }

    #[test]
    fn parses_valid_manifest() {
        let m = Manifest::parse(OK).unwrap();
        assert_eq!(m.name, "hello");
        assert!(m.has(Capability::Log));
    }

    #[test]
    fn gui_capabilities() {
        let src = OK.replace("[\"log\"]", "[\"log\", \"gfx\", \"input\"]");
        let m = Manifest::parse(&src).unwrap();
        assert!(m.has(Capability::Gfx) && m.has(Capability::Input));
        assert_eq!(Manifest::parse(&m.to_toml()).unwrap(), m);
    }

    #[test]
    fn toml_roundtrip() {
        let m = Manifest::parse(OK).unwrap();
        assert_eq!(Manifest::parse(&m.to_toml()).unwrap(), m);
    }

    #[test]
    fn empty_capabilities() {
        let m =
            Manifest::parse("name = \"a\"\nversion = \"1\"\nabi = \"0.2.0\"\ncapabilities = []")
                .unwrap();
        assert!(!m.has(Capability::Log));
    }

    #[test]
    fn rejects_unknown_capability() {
        let src = OK.replace("\"log\"", "\"root\"");
        assert_eq!(
            Manifest::parse(&src),
            Err(ManifestError::UnknownCapability("root".into()))
        );
    }

    #[test]
    fn rejects_missing_field() {
        assert_eq!(
            Manifest::parse("name = \"a\"\nabi = \"0.2.0\""),
            Err(ManifestError::MissingField("version"))
        );
    }

    #[test]
    fn rejects_incompatible_abi() {
        let src = OK.replace("abi = \"0.2.0\"", "abi = \"0.9.0\"");
        assert!(matches!(
            Manifest::parse(&src),
            Err(ManifestError::IncompatibleAbi(_))
        ));
    }

    #[test]
    fn rejects_unknown_field_and_syntax() {
        assert!(matches!(
            Manifest::parse("foo = \"x\""),
            Err(ManifestError::UnknownField { .. })
        ));
        assert_eq!(
            Manifest::parse("name \"x\""),
            Err(ManifestError::Syntax { line: 1 })
        );
    }
}
