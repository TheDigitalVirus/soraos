//! Lógica dos utilitários de texto do SORAOS (U1, ADR-028), pura e testável no host.
//!
//! Cada ferramenta é uma função `fn(&mut Io) -> u8` (código de saída) em seu módulo. O [`Io`] junta
//! argumentos, ambiente, entrada padrão, leitura de arquivos e os destinos de saída e erro; o app
//! (um componente por ferramenta, D3) só liga isso aos fluxos do WASI com a macro [`app!`].
//!
//! Mensagens em português, no formato `ferramenta: mensagem`.

pub use sora_host_common::net;

pub mod cksum;
pub mod extract;
pub mod gzip;
pub mod cut;
pub mod date;
pub mod diff;
pub mod env;
pub mod find;
pub mod grep;
pub mod head;
pub mod install;
pub mod opts;
pub mod host;
pub mod http;
pub mod ifconfig;
pub mod nc;
pub mod patch;
pub mod pkg;
pub mod update;

/// Reexportado para o `app!` (os apps não dependem do `host-common` diretamente).
pub use sora_host_common as host_common;
pub mod ping;
pub mod web;
pub mod sed;
pub mod sort;
pub mod tail;
pub mod tar;
pub mod tr;
pub mod unzip;
pub mod uniq;
pub mod wc;

/// Quanto de saída acumula antes de entregar ao destino.
const FLUSH_AT: usize = 32 * 1024;

/// Listagem de pasta: (nome, é pasta?).
pub type ListDir<'a> = dyn FnMut(&str) -> Result<Vec<(String, bool)>, String> + 'a;

/// Grava um arquivo (cria ou substitui).
pub type WriteFile<'a> = dyn FnMut(&str, &[u8]) -> Result<(), String> + 'a;

/// Apaga um arquivo.
pub type RemoveFile<'a> = dyn FnMut(&str) -> Result<(), String> + 'a;

/// Cria uma pasta (uma só; as de cima têm que existir).
pub type MakeDir<'a> = dyn FnMut(&str) -> Result<(), String> + 'a;

/// Renomeia (substituindo um arquivo de destino).
pub type RenameFile<'a> = dyn FnMut(&str, &str) -> Result<(), String> + 'a;

/// Entrada e saída de uma execução.
/// Relógio de parede (segundos Unix) e leitura de preferências do sistema (`utc-offset`, `language`).
#[derive(Clone, Copy)]
pub struct ClockEnv {
    pub wall: fn() -> u64,
    pub setting: fn(&str) -> String,
}

/// Pacotes do sistema (`sora:app/pkg`): o host confere e instala o que o `pkg` baixou.
pub trait PkgOps {
    fn index(&mut self, data: &[u8]) -> Result<String, String>;
    fn install(&mut self, name: &str, data: &[u8]) -> Result<String, String>;
    fn installed(&mut self) -> String;
    fn remove(&mut self, name: &str) -> Result<(), String>;
}

/// Atualização do sistema (`sora:app/update`): o host confere e grava o que o `update` baixou.
pub trait UpdateOps {
    fn status(&mut self) -> Result<sora_host_common::update::BootStatus, String>;
    /// Baixa e instala pelo kernel (só `http://`).
    fn install_url(&mut self, url: &str) -> Result<sora_host_common::update::Installed, String>;
    /// Confere o índice assinado do canal.
    fn check(&mut self, channel: &str, index: &[u8]) -> Result<String, String>;
    /// Arquivos do índice assinado (`nome tamanho sha256 arquivo` por linha), para o instalador.
    fn files(&mut self, _channel: &str, _index: &[u8]) -> Result<String, String> {
        Err(sora_host_common::update::not_available())
    }
    fn image_begin(&mut self, size: u64) -> Result<(), String>;
    fn image_write(&mut self, data: &[u8]) -> Result<(), String>;
    fn image_commit(&mut self) -> Result<sora_host_common::update::Installed, String>;
}

/// Um disco como o sistema o mostra (`sora:app/storage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskEntry {
    pub id: u32,
    pub name: String,
    pub sectors: u64,
    /// Protegido contra escrita (disco de boot, `/sys`, `/data`, USB, sem driver de escrita).
    pub read_only: bool,
}

/// Discos do sistema (`sora:app/storage`): o `install` grava neles.
pub trait StorageOps {
    fn disks(&mut self) -> Vec<DiskEntry>;
    /// `count` setores (1..=256) a partir de `lba`.
    fn read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String>;
    /// Grava 1..=256 setores inteiros e só volta com o dado durável.
    fn write(&mut self, disk: u32, lba: u64, data: &[u8]) -> Result<(), String>;
}

/// Aleatório e relógio para o TLS (ver [`Io::with_tls`]).
#[derive(Clone, Copy)]
pub struct TlsEnv {
    pub random: fn(&mut [u8]) -> bool,
    pub now: fn() -> u64,
}

pub struct Io<'a> {
    /// `args[0]` é o nome da ferramenta.
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    stdin: &'a mut dyn FnMut() -> Option<Vec<u8>>,
    read_file: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    /// Lista uma pasta: (nome, é pasta?).
    list_dir: Option<&'a mut ListDir<'a>>,
    write_file: Option<&'a mut WriteFile<'a>>,
    remove_file: Option<&'a mut RemoveFile<'a>>,
    make_dir: Option<&'a mut MakeDir<'a>>,
    rename_file: Option<&'a mut RenameFile<'a>>,
    /// Rede (`sora:app/net`): `ping`, `host`, `ifconfig`, `nc`, `curl`, `wget`.
    net: Option<&'a mut (dyn sora_host_common::net::Net + 'a)>,
    /// Aleatório forte e relógio (segundos Unix) para o TLS: `curl`/`wget` em `https://`.
    tls_env: Option<TlsEnv>,
    /// Relógio de parede e preferências (`date`).
    clock: Option<ClockEnv>,
    /// Pacotes (`pkg`).
    pkg: Option<&'a mut (dyn PkgOps + 'a)>,
    /// Atualização do sistema (`update`).
    update: Option<&'a mut (dyn UpdateOps + 'a)>,
    /// Discos (`install`).
    storage: Option<&'a mut (dyn StorageOps + 'a)>,
    /// Entrega bytes: `1` saída, `2` erro.
    sink: &'a mut dyn FnMut(u8, &[u8]),
    out: Vec<u8>,
    err: Vec<u8>,
}

impl<'a> Io<'a> {
    pub fn new(
        args: Vec<String>,
        env: Vec<(String, String)>,
        stdin: &'a mut dyn FnMut() -> Option<Vec<u8>>,
        read_file: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        sink: &'a mut dyn FnMut(u8, &[u8]),
    ) -> Self {
        Self { args, env, stdin, read_file, list_dir: None, write_file: None, remove_file: None, make_dir: None, rename_file: None, net: None, tls_env: None, clock: None, pkg: None, update: None, storage: None, sink, out: Vec::new(), err: Vec::new() }
    }

    /// Liga a listagem de pastas (`find`, `grep -r`).
    pub fn with_list(mut self, f: &'a mut ListDir<'a>) -> Self {
        self.list_dir = Some(f);
        self
    }

    /// Liga a escrita e a remoção de arquivos (`sed -i`, `patch`).
    pub fn with_write(mut self, w: &'a mut WriteFile<'a>, r: &'a mut RemoveFile<'a>) -> Self {
        self.write_file = Some(w);
        self.remove_file = Some(r);
        self
    }

    /// Liga a criação de pastas e a troca de nome (extração de `tar`/`unzip`).
    pub fn with_dirs(mut self, m: &'a mut MakeDir<'a>, r: &'a mut RenameFile<'a>) -> Self {
        self.make_dir = Some(m);
        self.rename_file = Some(r);
        self
    }

    /// Liga a rede (apps com a capability `net`).
    pub fn with_net(mut self, n: &'a mut (dyn sora_host_common::net::Net + 'a)) -> Self {
        self.net = Some(n);
        self
    }

    /// Liga o que o TLS precisa do ambiente: aleatório que falha fechado (`false` = sem entropia) e
    /// relógio de parede em segundos Unix.
    pub fn with_tls(mut self, random: fn(&mut [u8]) -> bool, now: fn() -> u64) -> Self {
        self.tls_env = Some(TlsEnv { random, now });
        self
    }

    /// Liga o relógio de parede e as preferências (`date`).
    pub fn with_clock(mut self, wall: fn() -> u64, setting: fn(&str) -> String) -> Self {
        self.clock = Some(ClockEnv { wall, setting });
        self
    }

    /// Liga os pacotes do sistema (apps com a capability `pkg`).
    pub fn with_pkg(mut self, p: &'a mut (dyn PkgOps + 'a)) -> Self {
        self.pkg = Some(p);
        self
    }

    /// Liga a atualização do sistema (apps com a capability `update`).
    pub fn with_update(mut self, u: &'a mut (dyn UpdateOps + 'a)) -> Self {
        self.update = Some(u);
        self
    }

    /// Liga os discos (apps com as capabilities `storage` e `disk-write`).
    pub fn with_storage(mut self, s: &'a mut (dyn StorageOps + 'a)) -> Self {
        self.storage = Some(s);
        self
    }

    /// Os discos do host; erro se não foram ligados.
    pub fn storage(&mut self) -> Result<&mut dyn StorageOps, String> {
        match self.storage.as_mut() {
            Some(s) => Ok(&mut **s),
            None => Err("acesso a discos indisponível neste sistema".to_string()),
        }
    }

    /// Uma linha da entrada padrão (sem o fim de linha); `None` no fim da entrada.
    pub fn read_line(&mut self) -> Option<String> {
        let chunk = (self.stdin)()?;
        Some(String::from_utf8_lossy(&chunk).trim_end_matches(['\r', '\n']).to_string())
    }

    /// A rede e os discos ao mesmo tempo (o download entrega os pedaços ao disco).
    pub(crate) fn net_and_storage(&mut self) -> Result<(&mut dyn sora_host_common::net::Net, &mut dyn StorageOps), String> {
        let n = self.net.as_mut().ok_or_else(|| "rede indisponível neste sistema".to_string())?;
        let s = self.storage.as_mut().ok_or_else(|| "acesso a discos indisponível neste sistema".to_string())?;
        Ok((&mut **n, &mut **s))
    }

    /// A atualização do host; erro se não foi ligada.
    pub fn update(&mut self) -> Result<&mut dyn UpdateOps, String> {
        match self.update.as_mut() {
            Some(u) => Ok(&mut **u),
            None => Err("atualização do sistema indisponível neste sistema".to_string()),
        }
    }

    /// A rede e a atualização ao mesmo tempo (o download entrega os pedaços à atualização).
    pub(crate) fn net_and_update(&mut self) -> Result<(&mut dyn sora_host_common::net::Net, &mut dyn UpdateOps), String> {
        let n = self.net.as_mut().ok_or_else(|| "rede indisponível neste sistema".to_string())?;
        let u = self.update.as_mut().ok_or_else(|| "atualização do sistema indisponível neste sistema".to_string())?;
        Ok((&mut **n, &mut **u))
    }

    /// Os pacotes do host; erro se não foram ligados.
    pub fn pkg(&mut self) -> Result<&mut dyn PkgOps, String> {
        match self.pkg.as_mut() {
            Some(p) => Ok(&mut **p),
            None => Err("pacotes indisponíveis neste sistema".to_string()),
        }
    }

    pub fn clock_env(&self) -> Option<ClockEnv> {
        self.clock
    }

    pub fn tls_env(&self) -> Option<TlsEnv> {
        self.tls_env
    }

    /// A rede do host; erro se não foi ligada.
    pub fn net(&mut self) -> Result<&mut dyn sora_host_common::net::Net, String> {
        match self.net.as_mut() {
            Some(n) => Ok(&mut **n),
            None => Err("rede indisponível neste sistema".to_string()),
        }
    }

    /// Cria a pasta `path`.
    pub fn make_dir(&mut self, path: &str) -> Result<(), String> {
        match self.make_dir.as_mut() {
            Some(f) => f(path),
            None => Err("criação de pastas indisponível".to_string()),
        }
    }

    /// Renomeia `from` para `to`; erro se o host não oferece (quem chama pode cair para gravar direto).
    pub fn rename_file(&mut self, from: &str, to: &str) -> Result<(), String> {
        match self.rename_file.as_mut() {
            Some(f) => f(from, to),
            None => Err("troca de nome indisponível".to_string()),
        }
    }

    /// Grava `data` em `path`.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        match self.write_file.as_mut() {
            Some(f) => f(path, data),
            None => Err("escrita de arquivos indisponível".to_string()),
        }
    }

    /// Apaga `path`.
    pub fn remove_file(&mut self, path: &str) -> Result<(), String> {
        match self.remove_file.as_mut() {
            Some(f) => f(path),
            None => Err("remoção de arquivos indisponível".to_string()),
        }
    }

    /// Conteúdo de uma pasta; erro se o host não oferece listagem.
    pub fn list(&mut self, path: &str) -> Result<Vec<(String, bool)>, String> {
        match self.list_dir.as_mut() {
            Some(f) => f(path),
            None => Err("listagem de pastas indisponível".to_string()),
        }
    }

    /// Nome da ferramenta (`args[0]`).
    pub fn name(&self) -> &str {
        self.args.first().map(String::as_str).unwrap_or("?")
    }

    /// Argumentos depois do nome.
    pub fn rest(&self) -> Vec<String> {
        self.args.iter().skip(1).cloned().collect()
    }

    /// Escreve na saída padrão.
    pub fn put(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
        if self.out.len() >= FLUSH_AT {
            self.flush_out();
        }
    }

    pub fn puts(&mut self, s: &str) {
        self.put(s.as_bytes());
    }

    /// Escreve uma mensagem no erro padrão (`nome: mensagem`).
    pub fn fail(&mut self, msg: &str) {
        self.flush_out(); // mantém a ordem entre saída e erro
        let line = format!("{}: {msg}\n", self.name());
        self.err.extend_from_slice(line.as_bytes());
        let e = core::mem::take(&mut self.err);
        (self.sink)(2, &e);
    }

    fn flush_out(&mut self) {
        if !self.out.is_empty() {
            let o = core::mem::take(&mut self.out);
            (self.sink)(1, &o);
        }
    }

    /// Entrega o que sobrou.
    pub fn finish(&mut self) {
        self.flush_out();
    }

    /// Toda a entrada padrão.
    pub fn stdin_all(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        while let Some(chunk) = (self.stdin)() {
            all.extend_from_slice(&chunk);
        }
        all
    }

    /// Conteúdo de `path`; `-` é a entrada padrão.
    pub fn input(&mut self, path: &str) -> Result<Vec<u8>, String> {
        if path == "-" {
            Ok(self.stdin_all())
        } else {
            (self.read_file)(path)
        }
    }

    /// Lê `path` ou avisa o erro (`não foi possível abrir 'x': ...`).
    pub fn input_or_fail(&mut self, path: &str) -> Option<Vec<u8>> {
        match self.input(path) {
            Ok(d) => Some(d),
            Err(e) => {
                self.fail(&format!("não foi possível abrir '{path}': {e}"));
                None
            }
        }
    }
}

/// Divide em linhas, mantendo o `\n` de cada uma (a última pode não ter).
pub fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            out.push(&data[start..=i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

/// Tira o `\n` do fim, se houver.
pub fn chomp(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\n").unwrap_or(line)
}

/// Ferramenta por nome (usada pelos testes e por um eventual binário multichamada).
pub fn run(io: &mut Io) -> u8 {
    let name = io.name().to_string();
    run_tool(&name, io)
}

/// Executa a ferramenta `name`. `inline(always)`: nos apps (`app!`), o nome é uma constante e o
/// compilador descarta todas as outras ferramentas, mantendo cada app pequeno.
#[inline(always)]
pub fn run_tool(name: &str, io: &mut Io) -> u8 {
    let code = match name {
        "true" => 0,
        "false" => 1,
        "env" => env::main(io),
        "date" => date::main(io),
        "pkg" => pkg::main(io),
        "update" => update::main(io),
        "install" => install::main(io),
        "gzip" => gzip::main(io, gzip::Mode::Auto),
        "gunzip" => gzip::main(io, gzip::Mode::Decompress),
        "zcat" => gzip::main(io, gzip::Mode::Cat),
        "tar" => tar::main(io),
        "unzip" => unzip::main(io),
        "find" => find::main(io),
        "grep" => grep::main(io),
        "head" => head::main(io),
        "tail" => tail::main(io),
        "wc" => wc::main(io),
        "cut" => cut::main(io),
        "diff" => diff::main(io),
        "patch" => patch::main(io),
        "sed" => sed::main(io),
        "tr" => tr::main(io),
        "uniq" => uniq::main(io),
        "sort" => sort::main(io),
        "cksum" => cksum::main(io),
        "ifconfig" => ifconfig::main(io),
        "host" => host::main(io),
        "ping" => ping::main(io),
        "nc" => nc::main(io),
        "curl" => web::curl(io),
        "wget" => web::wget(io),
        other => {
            let m = format!("ferramenta desconhecida: {other}");
            io.fail(&m);
            127
        }
    };
    io.finish();
    code
}

/// Liga uma ferramenta de [`run`] a um app do SDK: argumentos e ambiente do WASI, entrada e saída
/// pelos fluxos padrão, arquivos da pasta pessoal. O app precisa de `term` e `fs`.
///
/// ```ignore
/// sora_coreutils::app!(Head, "head");
/// ```
#[macro_export]
macro_rules! app {
    ($ty:ident, $tool:literal) => {
        /// Rede do app: `sora:app/net` pelo SDK (só funciona com a capability `net`).
        struct SdkNet;
        /// Aleatório do TLS: `wasi:random` (o Core falha fechado sem entropia de hardware).
        fn sdk_random(buf: &mut [u8]) -> bool {
            let b = ::sora_sdk::random::bytes(buf.len());
            if b.len() != buf.len() {
                return false;
            }
            buf.copy_from_slice(&b);
            true
        }
        /// Relógio de parede em segundos Unix (validade dos certificados).
        fn sdk_now() -> u64 {
            ::sora_sdk::time::wall().0
        }
        impl $crate::net::Net for SdkNet {
            fn link(&mut self) -> Result<$crate::net::Link, String> {
                ::sora_sdk::net::link().map(|l| $crate::net::Link {
                    up: l.up,
                    address: l.address,
                    gateway: l.gateway,
                    dns: l.dns,
                    mac: l.mac,
                })
            }
            fn resolve(&mut self, n: &str, t: u32) -> Result<String, String> {
                ::sora_sdk::net::resolve(n, t)
            }
            fn ping(&mut self, h: &str, t: u32) -> Result<u32, String> {
                ::sora_sdk::net::ping(h, t)
            }
            fn tcp_connect(&mut self, h: &str, p: u16, t: u32) -> Result<u32, String> {
                ::sora_sdk::net::calls::tcp_connect(h, p, t)
            }
            fn tcp_listen(&mut self, p: u16) -> Result<u32, String> {
                ::sora_sdk::net::calls::tcp_listen(p)
            }
            fn tcp_accept(&mut self, l: u32, t: u32) -> Result<u32, String> {
                ::sora_sdk::net::calls::tcp_accept(l, t)
            }
            fn tcp_send(&mut self, s: u32, d: &[u8]) -> Result<u32, String> {
                ::sora_sdk::net::calls::tcp_send(s, d)
            }
            fn tcp_recv(&mut self, s: u32, m: u32, t: u32) -> Result<Vec<u8>, String> {
                ::sora_sdk::net::calls::tcp_recv(s, m, t)
            }
            fn udp_bind(&mut self, p: u16) -> Result<u32, String> {
                ::sora_sdk::net::calls::udp_bind(p)
            }
            fn udp_send_to(&mut self, s: u32, h: &str, p: u16, d: &[u8]) -> Result<u32, String> {
                ::sora_sdk::net::calls::udp_send_to(s, h, p, d)
            }
            fn udp_recv_from(&mut self, s: u32, m: u32, t: u32) -> Result<$crate::net::Datagram, String> {
                ::sora_sdk::net::calls::udp_recv_from(s, m, t)
                    .map(|d| $crate::net::Datagram { from: d.source, port: d.port, data: d.data })
            }
            fn trust_roots(&mut self) -> Result<Vec<u8>, String> {
                ::sora_sdk::net::trust_roots()
            }
            fn close(&mut self, s: u32) {
                ::sora_sdk::net::calls::close(s)
            }
        }
        /// Pacotes do sistema pelo SDK (capability `pkg`).
        struct SdkPkg;
        impl $crate::PkgOps for SdkPkg {
            fn index(&mut self, d: &[u8]) -> Result<String, String> {
                ::sora_sdk::pkg::index(d)
            }
            fn install(&mut self, n: &str, d: &[u8]) -> Result<String, String> {
                ::sora_sdk::pkg::install(n, d)
            }
            fn installed(&mut self) -> String {
                ::sora_sdk::pkg::installed()
            }
            fn remove(&mut self, n: &str) -> Result<(), String> {
                ::sora_sdk::pkg::remove(n)
            }
        }
        /// Atualização do sistema pelo SDK (capability `update`).
        struct SdkUpdate;
        impl $crate::UpdateOps for SdkUpdate {
            fn status(&mut self) -> Result<$crate::host_common::update::BootStatus, String> {
                let s = ::sora_sdk::update::status()?;
                Ok($crate::host_common::update::BootStatus {
                    slot: match s.slot.as_str() { "A" => 0, "B" => 1, _ => $crate::host_common::update::RAMDISK },
                    generation: s.generation,
                    fell_back: s.fell_back,
                    staged: s.staged,
                })
            }
            fn install_url(&mut self, u: &str) -> Result<$crate::host_common::update::Installed, String> {
                ::sora_sdk::update::install(u).map(sdk_installed)
            }
            fn check(&mut self, c: &str, i: &[u8]) -> Result<String, String> {
                ::sora_sdk::update::check(c, i)
            }
            fn files(&mut self, c: &str, i: &[u8]) -> Result<String, String> {
                ::sora_sdk::update::files(c, i)
            }
            fn image_begin(&mut self, n: u64) -> Result<(), String> {
                ::sora_sdk::update::image_begin(n)
            }
            fn image_write(&mut self, d: &[u8]) -> Result<(), String> {
                ::sora_sdk::update::image_write(d)
            }
            fn image_commit(&mut self) -> Result<$crate::host_common::update::Installed, String> {
                ::sora_sdk::update::image_commit().map(sdk_installed)
            }
        }
        fn sdk_installed(i: ::sora_sdk::update::Installed) -> $crate::host_common::update::Installed {
            $crate::host_common::update::Installed {
                slot: match i.slot.as_str() { "A" => 0, "B" => 1, _ => $crate::host_common::update::RAMDISK },
                generation: i.generation,
                files: i.files,
            }
        }
        /// Discos pelo SDK (capabilities `storage` e `disk-write`).
        struct SdkStorage;
        impl $crate::StorageOps for SdkStorage {
            fn disks(&mut self) -> Vec<$crate::DiskEntry> {
                ::sora_sdk::storage::disks()
                    .into_iter()
                    .map(|d| $crate::DiskEntry { id: d.id, name: d.name, sectors: d.sectors, read_only: d.read_only })
                    .collect()
            }
            fn read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
                ::sora_sdk::storage::read(disk, lba, count)
            }
            fn write(&mut self, disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
                ::sora_sdk::storage::write(disk, lba, data)
            }
        }
        struct $ty;
        impl ::sora_sdk::App for $ty {
            fn run() -> Result<(), String> {
                let mut args = ::sora_sdk::env::args();
                if args.is_empty() {
                    args.push($tool.to_string());
                }
                args[0] = $tool.to_string();
                let env = ::sora_sdk::env::vars();
                let mut stdin = || ::sora_sdk::cli::read_chunk();
                let mut read_file = |p: &str| ::sora_sdk::fs::read(p);
                let mut list_dir = |p: &str| {
                    ::sora_sdk::fs::list(p).map(|v| v.into_iter().map(|e| (e.name, e.is_dir)).collect())
                };
                let mut write_file = |p: &str, d: &[u8]| ::sora_sdk::fs::write(p, d);
                let mut remove_file = |p: &str| ::sora_sdk::fs::remove(p);
                let mut make_dir = |p: &str| ::sora_sdk::fs::mkdir(p);
                let mut rename_file = |a: &str, b: &str| ::sora_sdk::fs::rename(a, b);
                let mut sink = |fd: u8, b: &[u8]| { ::sora_sdk::cli::write(fd, b); };
                let mut sdk_net = SdkNet;
                let mut sdk_pkg = SdkPkg;
                let mut sdk_update = SdkUpdate;
                let mut sdk_storage = SdkStorage;
                let mut io = $crate::Io::new(args, env, &mut stdin, &mut read_file, &mut sink)
                    .with_net(&mut sdk_net)
                    .with_tls(sdk_random, sdk_now)
                    .with_clock(sdk_now, ::sora_sdk::settings::get)
                    .with_pkg(&mut sdk_pkg)
                    .with_update(&mut sdk_update)
                    .with_storage(&mut sdk_storage)
                    .with_list(&mut list_dir)
                    .with_write(&mut write_file, &mut remove_file)
                    .with_dirs(&mut make_dir, &mut rename_file);
                let code = $crate::run_tool($tool, &mut io);
                if code != 0 {
                    ::sora_sdk::process::exit(code);
                }
                Ok(())
            }
        }
        ::sora_sdk::export_app!($ty);
    };
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::collections::BTreeMap;

    /// Resultado de uma execução de teste.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Out {
        pub out: String,
        pub err: String,
        pub code: u8,
        /// Arquivos gravados (`None` = apagado).
        pub written: BTreeMap<String, Option<String>>,
    }

    pub fn run_with(tool: &str, args: &[&str], stdin: &str, files: &[(&str, &str)]) -> Out {
        run_with_inner(tool, args, stdin, files, None)
    }

    /// Rede de mentira: cada `tcp_connect` entrega as respostas prontas (em pedaços) de uma
    /// conexão, depois fim do fluxo; guarda tudo que o app enviou.
    pub struct Canned {
        conns: std::collections::VecDeque<std::collections::VecDeque<Vec<u8>>>,
        cur: BTreeMap<u32, std::collections::VecDeque<Vec<u8>>>,
        next: u32,
        pub sent: Vec<u8>,
        pub open: usize,
    }

    impl Canned {
        pub fn new(chunks: &[&[u8]]) -> Self {
            Self::conns(vec![chunks.iter().map(|c| c.to_vec()).collect()])
        }
        pub fn conns(conns: Vec<Vec<Vec<u8>>>) -> Self {
            Self {
                conns: conns.into_iter().map(Into::into).collect(),
                cur: BTreeMap::new(),
                next: 1,
                sent: Vec::new(),
                open: 0,
            }
        }
        /// Uma conexão que chega a um servidor (`tcp_accept`) trazendo `data`.
        pub fn listener(data: &[u8]) -> Self {
            Self::new(&[data])
        }
        fn open_one(&mut self) -> Result<u32, String> {
            let c = self.conns.pop_front().ok_or("conexão recusada")?;
            let id = self.next;
            self.next += 1;
            self.cur.insert(id, c);
            self.open += 1;
            Ok(id)
        }
    }

    impl sora_host_common::net::Net for Canned {
        fn link(&mut self) -> Result<sora_host_common::net::Link, String> {
            Err("sem link".into())
        }
        fn resolve(&mut self, name: &str, _t: u32) -> Result<String, String> {
            Ok(if sora_host_common::net::parse_ipv4(name).is_some() { name.to_string() } else { "10.0.0.1".to_string() })
        }
        fn ping(&mut self, _h: &str, _t: u32) -> Result<u32, String> {
            Err("sem ping".into())
        }
        fn tcp_connect(&mut self, _h: &str, _p: u16, _t: u32) -> Result<u32, String> {
            self.open_one()
        }
        fn tcp_listen(&mut self, _p: u16) -> Result<u32, String> {
            self.open += 1;
            Ok(1000)
        }
        fn tcp_accept(&mut self, _l: u32, _t: u32) -> Result<u32, String> {
            self.open_one()
        }
        fn tcp_send(&mut self, s: u32, d: &[u8]) -> Result<u32, String> {
            if !self.cur.contains_key(&s) {
                return Err("socket inválido".into());
            }
            self.sent.extend_from_slice(d);
            Ok(d.len() as u32)
        }
        fn tcp_recv(&mut self, s: u32, _m: u32, _t: u32) -> Result<Vec<u8>, String> {
            Ok(self.cur.get_mut(&s).ok_or("socket inválido")?.pop_front().unwrap_or_default())
        }
        fn udp_bind(&mut self, _p: u16) -> Result<u32, String> {
            Err("sem udp".into())
        }
        fn udp_send_to(&mut self, _s: u32, _h: &str, _p: u16, _d: &[u8]) -> Result<u32, String> {
            Err("sem udp".into())
        }
        fn udp_recv_from(&mut self, _s: u32, _m: u32, _t: u32) -> Result<sora_host_common::net::Datagram, String> {
            Err("sem udp".into())
        }
        fn close(&mut self, s: u32) {
            if s == 1000 {
                self.open -= 1;
            } else if self.cur.remove(&s).is_some() {
                self.open -= 1;
            }
        }
    }

    /// Como [`run_with`], com a rede `net` ligada.
    pub fn run_net(tool: &str, args: &[&str], stdin: &str, net: &mut dyn sora_host_common::net::Net) -> Out {
        run_with_inner(tool, args, stdin, &[], Some(net))
    }

    /// Como [`run_net`], sem entrada nem arquivos (para olhar o que foi gravado).
    pub fn run_with_net(tool: &str, args: &[&str], net: &mut dyn sora_host_common::net::Net) -> Out {
        run_with_inner(tool, args, "", &[], Some(net))
    }

    fn run_with_inner(tool: &str, args: &[&str], stdin: &str, files: &[(&str, &str)], mut net: Option<&mut dyn sora_host_common::net::Net>) -> Out {
        let files: BTreeMap<String, Vec<u8>> =
            files.iter().map(|(k, v)| (k.to_string(), v.as_bytes().to_vec())).collect();
        let mut input = Some(stdin.as_bytes().to_vec());
        let mut stdin_fn = || input.take().filter(|d| !d.is_empty());
        let mut read = |p: &str| files.get(p).cloned().ok_or_else(|| "não existe".to_string());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut list = |p: &str| -> Result<Vec<(String, bool)>, String> {
            let pre = if p.is_empty() { String::new() } else { format!("{}/", p.trim_end_matches('/')) };
            let mut names: BTreeMap<String, bool> = BTreeMap::new();
            for k in files.keys() {
                if let Some(rest) = k.strip_prefix(&pre) {
                    match rest.split_once('/') {
                        Some((d, _)) => { names.insert(d.to_string(), true); }
                        None => { names.insert(rest.to_string(), false); }
                    }
                }
            }
            if names.is_empty() && !p.is_empty() { Err("não existe".into()) } else { Ok(names.into_iter().collect()) }
        };
        let mut written: BTreeMap<String, Option<String>> = BTreeMap::new();
        let wcell = std::cell::RefCell::new(&mut written);
        let mut wfile = |p: &str, d: &[u8]| -> Result<(), String> {
            wcell.borrow_mut().insert(p.to_string(), Some(String::from_utf8_lossy(d).into_owned()));
            Ok(())
        };
        let mut rfile = |p: &str| -> Result<(), String> {
            wcell.borrow_mut().insert(p.to_string(), None);
            Ok(())
        };
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut full = vec![tool.to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let env = vec![("A".to_string(), "1".to_string()), ("B".to_string(), "dois".to_string())];
        let mut io = Io::new(full, env, &mut stdin_fn, &mut read, &mut sink).with_list(&mut list).with_write(&mut wfile, &mut rfile);
        if let Some(n) = net.as_mut() {
            io = io.with_net(&mut **n);
        }
        let code = run(&mut io);
        drop(io);
        drop(wcell);
        Out { written, out: String::from_utf8_lossy(&out).into_owned(), err: String::from_utf8_lossy(&err).into_owned(), code }
    }

    /// Resultado de uma execução com sistema de arquivos em memória (binário, com pastas).
    pub struct FsOut {
        pub out: Vec<u8>,
        pub err: String,
        pub code: u8,
        pub files: BTreeMap<String, Vec<u8>>,
        pub dirs: std::collections::BTreeSet<String>,
    }

    /// Como [`run_with`], mas o disco é de verdade em memória: o que a ferramenta grava, cria ou
    /// renomeia aparece nas leituras seguintes. Caminhos relativos à raiz, sem `.`/`..`.
    pub fn run_fs(tool: &str, args: &[&str], stdin: &[u8], files: &[(&str, &[u8])]) -> FsOut {
        use std::cell::RefCell;
        use std::collections::BTreeSet;
        struct Mem {
            files: BTreeMap<String, Vec<u8>>,
            dirs: BTreeSet<String>,
        }
        impl Mem {
            fn parent_ok(&self, p: &str) -> bool {
                match p.rsplit_once('/') {
                    Some((d, _)) => self.dirs.contains(d),
                    None => true,
                }
            }
        }
        let mem = RefCell::new(Mem {
            files: files.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect(),
            dirs: BTreeSet::new(),
        });
        // pastas implícitas dos arquivos iniciais
        {
            let mut m = mem.borrow_mut();
            let keys: Vec<String> = m.files.keys().cloned().collect();
            for k in keys {
                let mut acc = String::new();
                let parts: Vec<&str> = k.split('/').collect();
                for part in &parts[..parts.len() - 1] {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    m.dirs.insert(acc.clone());
                }
            }
        }
        let mut input = Some(stdin.to_vec());
        let mut stdin_fn = || input.take().filter(|d| !d.is_empty());
        let mut read = |p: &str| mem.borrow().files.get(p).cloned().ok_or_else(|| "não existe".to_string());
        let mut list = |p: &str| -> Result<Vec<(String, bool)>, String> {
            let m = mem.borrow();
            let p = p.trim_end_matches('/');
            if !p.is_empty() && !m.dirs.contains(p) {
                return Err("não existe".into());
            }
            let pre = if p.is_empty() { String::new() } else { format!("{p}/") };
            let mut names: BTreeMap<String, bool> = BTreeMap::new();
            for k in m.files.keys() {
                if let Some(rest) = k.strip_prefix(&pre) {
                    if !rest.contains('/') {
                        names.insert(rest.to_string(), false);
                    }
                }
            }
            for d in m.dirs.iter() {
                if let Some(rest) = d.strip_prefix(&pre) {
                    if !rest.contains('/') && !rest.is_empty() {
                        names.insert(rest.to_string(), true);
                    }
                }
            }
            Ok(names.into_iter().collect())
        };
        let mut wfile = |p: &str, d: &[u8]| -> Result<(), String> {
            let mut m = mem.borrow_mut();
            if !m.parent_ok(p) {
                return Err("a pasta não existe".into());
            }
            if m.dirs.contains(p) {
                return Err("é uma pasta".into());
            }
            m.files.insert(p.to_string(), d.to_vec());
            Ok(())
        };
        let mut rfile = |p: &str| -> Result<(), String> {
            mem.borrow_mut().files.remove(p).map(|_| ()).ok_or_else(|| "não existe".to_string())
        };
        let mut mkdir = |p: &str| -> Result<(), String> {
            let mut m = mem.borrow_mut();
            if !m.parent_ok(p) {
                return Err("a pasta de cima não existe".into());
            }
            if m.dirs.contains(p) || m.files.contains_key(p) {
                return Err("já existe".into());
            }
            m.dirs.insert(p.to_string());
            Ok(())
        };
        let mut rename = |a: &str, b: &str| -> Result<(), String> {
            let mut m = mem.borrow_mut();
            if m.dirs.contains(b) {
                return Err("destino é uma pasta".into());
            }
            let d = m.files.remove(a).ok_or_else(|| "não existe".to_string())?;
            m.files.insert(b.to_string(), d);
            Ok(())
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut full = vec![tool.to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let mut io = Io::new(full, Vec::new(), &mut stdin_fn, &mut read, &mut sink)
            .with_list(&mut list)
            .with_write(&mut wfile, &mut rfile)
            .with_dirs(&mut mkdir, &mut rename);
        let code = run(&mut io);
        drop(io);
        let m = mem.into_inner();
        FsOut { out, err: String::from_utf8_lossy(&err).into_owned(), code, files: m.files, dirs: m.dirs }
    }

    pub fn run1(tool: &str, args: &[&str], stdin: &str) -> String {
        let o = run_with(tool, args, stdin, &[]);
        assert_eq!(o.code, 0, "{tool} {args:?}: {}", o.err);
        o.out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;

    #[test]
    fn true_false_unknown() {
        assert_eq!(run_with("true", &[], "", &[]).code, 0);
        assert_eq!(run_with("false", &[], "", &[]).code, 1);
        assert_eq!(run_with("nada", &[], "", &[]).code, 127);
    }
}
