//! O que o runtime precisa do host: `sora:app/surface`, `sora:app/input` e o
//! subconjunto WASI (A1c: argumentos/ambiente, relógios, aleatório).
//!
//! - [`Headless`]: superfícies em memória (regras de `host_common::gfx`) e fila
//!   de eventos — usado nos testes do host.
//! - [`NoPlatform`]: sem gráficos (ex.: conformance A0 em ring 0 no kernel).
//! - No processo de ring 3, `user/appvm` implementa via syscalls.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::ToString;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use sora_host_common::ipc::{Detached, Grant, Hub, Pid};
use sora_host_common::wm::{Registry, WindowInfo};

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use sora_host_common::Manifest;

use sora_host_common::fs::{Entry, Fs, FsError, MemFs};
use sora_host_common::gfx::{Frame, InputEvent, Surfaces};
use sora_host_common::keys::Key;
use sora_host_common::storage::{DiskInfo, SECTOR, check_read, no_disk};
use sora_host_common::wasi::EDITION_VAR;

/// `Fs` = `sora:app/fs` (pasta pessoal do usuário).
pub trait Platform: Fs {
    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String>;
    /// `damage`: (x, y, largura, altura).
    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String>;
    fn destroy(&mut self, id: u32);
    /// Muda o tamanho da superfície `id` (o app recebeu o evento `resize`). Padrão: recusa.
    fn resize(&mut self, _id: u32, _width: u32, _height: u32) -> Result<(), String> {
        Err("esta plataforma não redimensiona superfícies".into())
    }

    /// Memória dos buffers de um swapchain, compartilhada com o compositor (o app escreve direto
    /// nela). `None` = a plataforma não tem (os buffers ficam no runtime e `present` copia).
    fn create_swapchain_mem(
        &mut self,
        _id: u32,
        _count: u32,
        _bytes: usize,
    ) -> Option<Result<Vec<Box<dyn sora_host_common::gfx::BufMem>>, String>> {
        None
    }
    /// Entrega ao compositor o buffer `buffer` de um swapchain com memória da plataforma.
    fn present_buffer(&mut self, _id: u32, _buffer: u32, _damage: &[(u32, u32, u32, u32)]) -> Result<(), String> {
        Err("a plataforma não tem swapchain com memória compartilhada".into())
    }
    /// Próximo buffer que o compositor terminou de ler (release), se houver.
    fn poll_buffer_release(&mut self, _id: u32) -> Option<u32> {
        None
    }
    fn poll(&mut self) -> Option<InputEvent>;
    /// Espera até `timeout_ms` por um evento (padrão: igual a `poll`).
    fn wait(&mut self, _timeout_ms: u32) -> Option<InputEvent> {
        self.poll()
    }

    /// Diretório de trabalho inicial (herdado de quem iniciou o app), relativo à raiz da pasta
    /// pessoal; `""` = raiz.
    fn initial_cwd(&mut self) -> String {
        String::new()
    }
    /// O app mudou de diretório de trabalho (`fs.chdir`); a plataforma guarda para os filhos.
    fn cwd_changed(&mut self, _cwd: &str) {}

    /// Argumentos do app **depois** do nome (o runtime põe o nome na frente).
    fn args(&mut self) -> Vec<String>;
    /// Ambiente (`wasi:cli/environment.get-environment`). Deve conter
    /// `SORA_EDITION`.
    fn env(&mut self) -> Vec<(String, String)>;
    /// Relógio monotônico em nanossegundos (origem arbitrária).
    fn monotonic_ns(&mut self) -> u64;
    /// Resolução do relógio monotônico, em nanossegundos.
    fn monotonic_resolution_ns(&mut self) -> u64;
    /// Relógio de parede: (segundos, nanossegundos) desde 1970-01-01 UTC.
    fn wall_clock(&mut self) -> (u64, u32);
    /// Preenche `buf` com bytes aleatórios criptograficamente seguros.
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String>;

    /// Entrada padrão (U0, ADR-028): bytes novos, `None` = a fonte acabou. `block` espera
    /// até haver bytes; sem ele, `Some(vazio)` = nada agora. Sem ligação, vem do terminal,
    /// linha a linha (só com `block`).
    fn stdio_read(&mut self, block: bool) -> Option<Vec<u8>> {
        if !block {
            return Some(Vec::new());
        }
        self.term_read_line().map(|l| {
            let mut b = l.into_bytes();
            b.push(b'\n');
            b
        })
    }

    /// `proc.spawn-io`: como `proc_spawn`, mas as primeiras pontas de `ends` (uma por bit de
    /// `mask`: 1 entrada, 2 saída, 4 erro) viram os fluxos padrão do filho.
    fn proc_spawn_io(
        &mut self,
        name: &str,
        args: &[String],
        ends: &[u32],
        mask: u8,
    ) -> Result<u32, String> {
        if mask == 0 {
            self.proc_spawn(name, args, ends)
        } else {
            Err(String::from("esta plataforma não liga fluxos padrão a pontas"))
        }
    }

    /// Saída padrão (`fd` 1) ou erro (`fd` 2) do app (U0, ADR-028). Sem ligação, vai ao terminal.
    fn stdio_write(&mut self, _fd: u8, data: &[u8]) {
        self.term_write(&String::from_utf8_lossy(data));
    }

    /// `sora:app/term`
    fn term_write(&mut self, text: &str);
    fn term_size(&mut self) -> (u32, u32);
    /// Linha digitada (sem `\n`); `None` = fim da entrada.
    fn term_read_line(&mut self) -> Option<String>;
    /// Tecla crua, sem eco; `None` = fim da entrada.
    fn term_read_key(&mut self) -> Option<Key>;

    /// `sora:app/proc`: executa o app `name` até o fim (mensagens de
    /// `host_common::proc`).
    fn proc_run(&mut self, name: &str, args: &[String]) -> Result<(), String>;
    fn proc_list(&mut self) -> Vec<String>;

    /// `sora:app/storage` (somente leitura; regras de `host_common::storage`).
    fn storage_disks(&mut self) -> Vec<DiskInfo>;
    fn storage_read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String>;
    /// Grava setores (I5c). Por padrão, o host protege todos os discos.
    fn storage_write(&mut self, disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
        let _ = (disk, lba, data);
        Err(sora_host_common::storage::PROTECTED.into())
    }

    /// `sora:app/update` (C9b): estado do boot A/B. Só o Core implementa.
    fn update_status(&mut self) -> Result<sora_host_common::update::BootStatus, String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.check` (I6): confere o índice assinado do canal.
    fn update_check(&mut self, _channel: &str, _index: &[u8]) -> Result<String, String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.files` (I5f): lista os arquivos do índice assinado do canal.
    fn update_files(&mut self, _channel: &str, _index: &[u8]) -> Result<String, String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.image-begin` (I6): começa a receber a imagem.
    fn update_image_begin(&mut self, _size: u64) -> Result<(), String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.image-write` (I6): anexa um pedaço.
    fn update_image_write(&mut self, _data: &[u8]) -> Result<(), String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.image-commit` (I6): confere e grava no slot inativo.
    fn update_image_commit(&mut self) -> Result<sora_host_common::update::Installed, String> {
        Err(sora_host_common::update::not_available())
    }
    /// `update.install` (C9b): baixa e instala no slot inativo.
    fn update_install(
        &mut self,
        _url: &str,
    ) -> Result<sora_host_common::update::Installed, String> {
        Err(sora_host_common::update::not_available())
    }

    /// `sora:app/settings`: valor de `key` (vazio se não existe).
    fn settings_get(&mut self, _key: &str) -> String {
        String::new()
    }
    /// `settings.set`: altera e grava (erro se a chave/valor for inválido).
    fn settings_set(&mut self, _key: &str, _value: &str) -> Result<(), String> {
        Err(String::from("preferências indisponíveis neste host"))
    }

    /// `sysinfo.list` (ADR-026): árvore do sistema (somente leitura; a pasta pessoal é `/data/home`).
    fn vfs_list(&mut self, _path: &str) -> Result<Vec<sora_host_common::sysinfo::VEntry>, String> {
        Err(String::from("árvore do sistema indisponível neste host"))
    }
    fn vfs_volume(&mut self, _path: &str) -> Result<sora_host_common::sysinfo::Volume, String> {
        Err(String::from("volumes indisponíveis neste host"))
    }
    /// Só dentro da pasta pessoal.
    fn vfs_rename(&mut self, _from: &str, _to: &str) -> Result<(), String> {
        Err(String::from("renomear indisponível neste host"))
    }
    /// `sora:app/net` (ADR-032): a rede do host; `None` = sem rede.
    fn net(&mut self) -> Option<&mut dyn sora_host_common::net::Net> {
        None
    }
    fn sys_stats(&mut self) -> sora_host_common::sysinfo::Stats {
        sora_host_common::sysinfo::Stats::default()
    }
    fn sys_procs(&mut self) -> Vec<sora_host_common::sysinfo::ProcInfo> {
        Vec::new()
    }

    /// `proc.spawn` (A4a): inicia sem esperar, passando as pontas `ends`.
    fn proc_spawn(&mut self, name: &str, _args: &[String], _ends: &[u32]) -> Result<u32, String> {
        Err(sora_host_common::proc::not_found(name))
    }
    /// `proc.wait` (A4a): `None` = ainda rodando.
    fn proc_wait(&mut self, pid: u32, _timeout_ms: u32) -> Option<Result<(), String>> {
        Some(Err(sora_host_common::ipc::no_child(pid)))
    }
    /// `proc.kill` (I0): encerra o filho `job` (o mesmo identificador de `proc_wait`).
    fn proc_kill(&mut self, job: u32) -> Result<(), String> {
        Err(sora_host_common::proc::no_process(job))
    }
    /// `proc.kill-pid` (I0): encerra qualquer app pelo pid de `sys_procs` (exige `proc-admin`;
    /// a capability já foi conferida pelo chamador).
    fn proc_kill_pid(&mut self, _pid: u32) -> Result<(), String> {
        Err(sora_host_common::proc::KILL_PID_UNSUPPORTED.into())
    }

    /// `sora:app/pkg` (I4b, ADR-037): confere o índice baixado. A capability `pkg` já foi conferida.
    fn pkg_index(&mut self, _data: &[u8]) -> Result<String, String> {
        Err(NO_PKG.into())
    }
    /// `pkg.install`: confere e instala o `.sorapkg` baixado.
    fn pkg_install(&mut self, _name: &str, _data: &[u8]) -> Result<String, String> {
        Err(NO_PKG.into())
    }
    /// `pkg.list`: `nome versão` por linha.
    fn pkg_list(&mut self) -> String {
        String::new()
    }
    /// `pkg.remove`.
    fn pkg_remove(&mut self, _name: &str) -> Result<(), String> {
        Err(NO_PKG.into())
    }

    /// `sora:app/power` (ADR-042): pede o desligamento. A capability `power` já foi conferida.
    fn power_off(&mut self) -> Result<(), String> {
        Err("esta plataforma não desliga o computador".into())
    }

    /// `sora:app/ipc` (A4a; regras de `host_common::ipc`).
    fn ipc_channel(&mut self) -> Result<(u32, u32), String> {
        Err(NO_IPC.into())
    }
    fn ipc_send(&mut self, _end: u32, _msg: &[u8]) -> Result<(), String> {
        Err(NO_IPC.into())
    }
    fn ipc_recv(&mut self, _end: u32, _timeout_ms: u32) -> Result<Option<Vec<u8>>, String> {
        Err(NO_IPC.into())
    }
    fn ipc_close(&mut self, _end: u32) {}
    fn ipc_inherited(&mut self) -> Vec<u32> {
        Vec::new()
    }
    /// `ipc.send-handle` (H1): a mensagem leva o arquivo e os direitos de `grant`.
    fn ipc_send_grant(&mut self, _end: u32, _grant: Grant) -> Result<(), String> {
        Err(NO_IPC.into())
    }
    /// `ipc.send-surface` (H1, passo 4): só o Core compartilha superfícies.
    fn ipc_send_surface(&mut self, _end: u32, _surface: u32, _rights: u32) -> Result<(), String> {
        Err(NO_SURFACE_SHARE.into())
    }
    /// `ipc.recv-surface` (H1, passo 4).
    fn ipc_recv_surface(&mut self, _end: u32, _timeout_ms: u32) -> Result<Option<u32>, String> {
        Err(NO_SURFACE_SHARE.into())
    }
    /// `ipc.recv-handle` (H1).
    fn ipc_recv_grant(&mut self, _end: u32, _timeout_ms: u32) -> Result<Option<Grant>, String> {
        Err(NO_IPC.into())
    }

    /// O runtime vai rodar o app `name` (chamado uma vez, antes de `run`).
    fn started(&mut self, _name: &str) {}

    /// `sora:app/wm` (A4b; regras de `host_common::wm`).
    fn wm_windows(&mut self) -> Vec<WindowInfo> {
        Vec::new()
    }
    fn wm_focus(&mut self, id: u32) -> Result<(), String> {
        Err(sora_host_common::wm::no_window(id))
    }
    fn wm_screen(&mut self) -> (u32, u32) {
        sora_host_common::wm::HEADLESS_SCREEN
    }
    fn wm_desktop(&mut self) -> Result<u32, String> {
        Err(NO_DESKTOP.into())
    }
}

/// Erro de `wm.desktop` num host sem tela.
pub const NO_DESKTOP: &str = "área de trabalho indisponível neste host";

/// Mensagem de hosts sem repositório de pacotes.
pub const NO_PKG: &str = "pacotes indisponíveis neste host";
/// Erro de `ipc` num host sem canais.
const NO_IPC: &str = "canais indisponíveis neste host";
/// Superfícies só são compartilhadas no SORAOS Core (H1, passo 4).
pub const NO_SURFACE_SHARE: &str = "indisponível nesta edição";

/// Host sem gráficos nem entrada.
pub struct NoPlatform;

impl Platform for NoPlatform {
    fn create(&mut self, _: &str, _: u32, _: u32) -> Result<u32, String> {
        Err("este host não tem gráficos".into())
    }
    fn present(&mut self, _: u32, _: Vec<u8>, _: &[(u32, u32, u32, u32)]) -> Result<(), String> {
        Err("este host não tem gráficos".into())
    }
    fn destroy(&mut self, _: u32) {}
    fn poll(&mut self) -> Option<InputEvent> {
        None
    }
    fn args(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn env(&mut self) -> Vec<(String, String)> {
        vec![(EDITION_VAR.into(), "core".into())]
    }
    fn monotonic_ns(&mut self) -> u64 {
        0
    }
    fn monotonic_resolution_ns(&mut self) -> u64 {
        1
    }
    fn wall_clock(&mut self) -> (u64, u32) {
        (0, 0)
    }
    fn random(&mut self, _: &mut [u8]) -> Result<(), String> {
        Err("este host não tem fonte de aleatoriedade".into())
    }
    fn term_write(&mut self, _: &str) {}
    fn term_size(&mut self) -> (u32, u32) {
        (80, 25)
    }
    fn term_read_line(&mut self) -> Option<String> {
        None
    }
    fn term_read_key(&mut self) -> Option<Key> {
        None
    }
    fn proc_run(&mut self, name: &str, _: &[String]) -> Result<(), String> {
        Err(sora_host_common::proc::not_found(name))
    }
    fn proc_list(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn storage_disks(&mut self) -> Vec<DiskInfo> {
        Vec::new()
    }
    fn storage_read(&mut self, disk: u32, _: u64, _: u32) -> Result<Vec<u8>, String> {
        Err(sora_host_common::storage::no_disk(disk))
    }
}

fn no_fs<T>() -> Result<T, FsError> {
    Err(FsError::Io("este host não tem arquivos".into()))
}

impl Fs for NoPlatform {
    fn read(&mut self, _: &str) -> Result<Vec<u8>, FsError> {
        no_fs()
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), FsError> {
        no_fs()
    }
    fn list(&mut self, _: &str) -> Result<Vec<Entry>, FsError> {
        no_fs()
    }
    fn mkdir(&mut self, _: &str) -> Result<(), FsError> {
        no_fs()
    }
    fn remove(&mut self, _: &str) -> Result<(), FsError> {
        no_fs()
    }
}

/// Superfícies em memória, eventos pré-carregados e relógios/aleatório
/// determinísticos (testes do host).
/// Loopback de rede compartilhado entre um `Headless` e seus filhos (mesmo estado, como numa
/// máquina só).
#[derive(Clone, Default)]
pub struct SharedNet(pub Rc<RefCell<sora_host_common::net::Loop>>);

impl sora_host_common::net::Net for SharedNet {
    fn link(&mut self) -> Result<sora_host_common::net::Link, String> {
        self.0.borrow_mut().link()
    }
    fn resolve(&mut self, name: &str, t: u32) -> Result<String, String> {
        self.0.borrow_mut().resolve(name, t)
    }
    fn ping(&mut self, host: &str, t: u32) -> Result<u32, String> {
        self.0.borrow_mut().ping(host, t)
    }
    fn tcp_connect(&mut self, host: &str, port: u16, t: u32) -> Result<u32, String> {
        self.0.borrow_mut().tcp_connect(host, port, t)
    }
    fn tcp_listen(&mut self, port: u16) -> Result<u32, String> {
        self.0.borrow_mut().tcp_listen(port)
    }
    fn tcp_accept(&mut self, l: u32, t: u32) -> Result<u32, String> {
        self.0.borrow_mut().tcp_accept(l, t)
    }
    fn tcp_send(&mut self, s: u32, d: &[u8]) -> Result<u32, String> {
        self.0.borrow_mut().tcp_send(s, d)
    }
    fn tcp_recv(&mut self, s: u32, max: u32, t: u32) -> Result<Vec<u8>, String> {
        self.0.borrow_mut().tcp_recv(s, max, t)
    }
    fn udp_bind(&mut self, port: u16) -> Result<u32, String> {
        self.0.borrow_mut().udp_bind(port)
    }
    fn udp_send_to(&mut self, s: u32, host: &str, port: u16, d: &[u8]) -> Result<u32, String> {
        self.0.borrow_mut().udp_send_to(s, host, port, d)
    }
    fn udp_recv_from(&mut self, s: u32, max: u32, t: u32) -> Result<sora_host_common::net::Datagram, String> {
        self.0.borrow_mut().udp_recv_from(s, max, t)
    }
    fn close(&mut self, s: u32) {
        self.0.borrow_mut().close(s)
    }
}

pub struct Headless {
    pub surfaces: Surfaces,
    pub events: VecDeque<InputEvent>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Relógio monotônico simulado: avança 1 ms a cada leitura.
    pub clock_ns: u64,
    /// Relógio de parede fixo (padrão: 2026-01-01 00:00:00 UTC).
    pub wall: (u64, u32),
    rng: u64,
    /// Linhas para `term.read-line` (acabou = fim da entrada).
    pub term_input: VecDeque<String>,
    /// Teclas para `term.read-key` (acabou = fim da entrada).
    pub term_keys: VecDeque<Key>,
    /// Tudo o que o app escreveu no terminal.
    pub term_output: String,
    /// Pasta pessoal em memória.
    pub fs: MemFs,
    /// Preferências (`sora:app/settings`), em memória.
    pub prefs: sora_host_common::settings::Prefs,
    /// Rede de loopback em memória, compartilhada com os filhos (ADR-032).
    pub net: SharedNet,
    /// Apps instalados para `proc.run`: nome → (manifesto, componente).
    pub apps: BTreeMap<String, (Manifest, Rc<Vec<u8>>)>,
    /// Diretório de trabalho (herdado pelos filhos).
    pub cwd: String,
    /// Nível deste app (0 = o primeiro).
    pub depth: usize,
    /// Combustível de cada app filho.
    pub child_fuel: u64,
    /// Discos para `sora:app/storage`: (nome, imagem). id = posição.
    pub disks: Vec<(String, Rc<Vec<u8>>)>,
    /// Canais (A4a), compartilhados com os filhos; este app é `pid`.
    pub ipc: Rc<RefCell<Hub>>,
    pub pid: Pid,
    next_pid: Rc<Cell<Pid>>,
    /// Filhos de `spawn` que ainda não rodaram (o Headless é de uma thread só:
    /// eles rodam inteiros quando o pai espera por algo — `recv` sem mensagem
    /// ou `wait`).
    pending: Vec<Pending>,
    /// Janelas (A4b), compartilhadas com os filhos; `app` é o nome deste app.
    pub wm: Rc<RefCell<Registry>>,
    app: String,
    /// Resultados de filhos que já terminaram.
    finished: BTreeMap<u32, Result<(), String>>,
    next_child: u32,
}

struct Pending {
    id: u32,
    name: String,
    manifest: Manifest,
    wasm: Rc<Vec<u8>>,
    args: Vec<String>,
    ends: Vec<Detached>,
    /// Bits dos fluxos padrão ligados às primeiras pontas (`proc.spawn-io`).
    stdio: u8,
}

impl Default for Headless {
    fn default() -> Self {
        Self {
            surfaces: Surfaces::default(),
            events: VecDeque::new(),
            args: Vec::new(),
            cwd: String::new(),
            env: vec![(EDITION_VAR.into(), "core".into())],
            clock_ns: 0,
            wall: (1_767_225_600, 0),
            rng: 0x5EED_5014_0505,
            term_input: VecDeque::new(),
            term_keys: VecDeque::new(),
            term_output: String::new(),
            fs: MemFs::default(),
            prefs: sora_host_common::settings::Prefs::default(),
            net: SharedNet::default(),
            apps: BTreeMap::new(),
            depth: 0,
            child_fuel: 10_000_000,
            disks: Vec::new(),
            ipc: Rc::new(RefCell::new(Hub::new())),
            pid: 1,
            next_pid: Rc::new(Cell::new(2)),
            pending: Vec::new(),
            wm: Rc::new(RefCell::new(Registry::new())),
            app: String::new(),
            finished: BTreeMap::new(),
            next_child: 0,
        }
    }
}

impl Headless {
    pub fn with_events(events: impl IntoIterator<Item = InputEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
            ..Self::default()
        }
    }

    pub fn into_frames(self) -> Vec<Frame> {
        self.surfaces.into_frames()
    }

    fn spawn_with(
        &mut self,
        name: &str,
        args: &[String],
        ends: &[u32],
        mask: u8,
    ) -> Result<u32, String> {
        let Some((manifest, wasm)) = self.apps.get(name).cloned() else {
            return Err(sora_host_common::proc::not_found(name));
        };
        let ends = self.ipc.borrow_mut().detach(self.pid, ends)?;
        self.next_child += 1;
        self.pending.push(Pending {
            id: self.next_child,
            name: name.into(),
            manifest,
            wasm,
            args: args.to_vec(),
            ends,
            stdio: mask,
        });
        Ok(self.next_child)
    }

    /// Roda, até o fim, os filhos de `spawn` que estão esperando.
    fn run_pending(&mut self) {
        for job in core::mem::take(&mut self.pending) {
            let pid = self.next_pid.get();
            self.next_pid.set(pid + 1);
            self.ipc.borrow_mut().add_process_io(pid, job.ends, job.stdio);
            let child = Headless {
                args: job.args,
                env: self.env.clone(),
                apps: self.apps.clone(),
                cwd: self.cwd.clone(),
                depth: self.depth,
                child_fuel: self.child_fuel,
                disks: self.disks.clone(),
                ipc: self.ipc.clone(),
                pid,
                next_pid: self.next_pid.clone(),
                wm: self.wm.clone(),
                net: self.net.clone(),
                // A pasta pessoal é uma só: o filho enxerga os arquivos do pai e vice-versa.
                fs: core::mem::take(&mut self.fs),
                ..Headless::default()
            };
            let (r, mut child) = crate::run_with(&job.manifest, &job.wasm, self.child_fuel, child);
            self.fs = core::mem::take(&mut child.fs);
            // Netos que o filho não esperou rodam agora (o filho acabou).
            child.run_pending();
            self.ipc.borrow_mut().remove_process(pid);
            self.wm.borrow_mut().remove_owner(pid);
            self.finished
                .insert(job.id, crate::proc_result(&r, &job.name));
        }
    }
}

impl Platform for Headless {
    fn net(&mut self) -> Option<&mut dyn sora_host_common::net::Net> {
        Some(&mut self.net)
    }
    fn settings_get(&mut self, key: &str) -> String {
        self.prefs.get(key).unwrap_or_default()
    }
    fn settings_set(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.prefs.set(key, value)
    }
    fn vfs_list(&mut self, path: &str) -> Result<Vec<sora_host_common::sysinfo::VEntry>, String> {
        use sora_host_common::sysinfo::{VEntry, in_home, normalize};
        let p = normalize(path).ok_or_else(|| format!("caminho inválido: {path}"))?;
        let dir = |n: &str| VEntry { name: n.into(), is_dir: true, size: 0, mtime: 0 };
        match p.as_str() {
            "/" => Ok(vec![dir("bin"), dir("data"), dir("etc")]),
            "/bin" => Ok(vec![VEntry { name: "hello".into(), is_dir: false, size: 1234, mtime: 0 }]),
            "/etc" => Ok(Vec::new()),
            "/data" => Ok(vec![dir("home")]),
            _ if in_home(&p) => {
                let rel = p.strip_prefix("/data/home").unwrap_or("");
                self.fs
                    .list(rel)
                    .map(|v| {
                        v.into_iter()
                            .map(|e| VEntry { name: e.name, is_dir: e.is_dir, size: e.size, mtime: 1_700_000_000 })
                            .collect()
                    })
                    .map_err(|e| e.to_string())
            }
            _ => Err(format!("não existe: {p}")),
        }
    }
    fn vfs_volume(&mut self, path: &str) -> Result<sora_host_common::sysinfo::Volume, String> {
        use sora_host_common::sysinfo::{Volume, in_home, normalize};
        let p = normalize(path).ok_or_else(|| format!("caminho inválido: {path}"))?;
        if in_home(&p) || p == "/data" {
            Ok(Volume { total: 256 << 20, free: 128 << 20, read_only: false })
        } else {
            Ok(Volume { total: 11 << 20, free: 0, read_only: true })
        }
    }
    fn vfs_rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        use sora_host_common::sysinfo::{in_home, normalize};
        let (Some(f), Some(t)) = (normalize(from), normalize(to)) else {
            return Err(String::from("caminho inválido"));
        };
        if !in_home(&f) || !in_home(&t) {
            return Err(String::from("só a pasta pessoal pode ser alterada"));
        }
        let (f, t) = (f.trim_start_matches("/data/home"), t.trim_start_matches("/data/home"));
        let data = self.fs.read(f).map_err(|e| e.to_string())?;
        if self.fs.list(t).is_ok() || self.fs.read(t).is_ok() {
            return Err(format!("já existe: {t}"));
        }
        self.fs.write(t, &data).map_err(|e| e.to_string())?;
        self.fs.remove(f).map_err(|e| e.to_string())
    }
    fn sys_stats(&mut self) -> sora_host_common::sysinfo::Stats {
        sora_host_common::sysinfo::Stats {
            uptime_ms: 4242,
            mem_total: 512 << 20,
            mem_apps: 11 << 20,
            mem_kernel: 1 << 20,
            mem_free: 500 << 20,
            net_rx: 1300,
            net_tx: 684,
            switches: 31,
            cpus: 1,
            cpu_permille: 80,
        }
    }
    fn sys_procs(&mut self) -> Vec<sora_host_common::sysinfo::ProcInfo> {
        vec![sora_host_common::sysinfo::ProcInfo {
            pid: 7,
            name: "init".into(),
            state: 1,
            threads: 1,
            cpu_permille: 0,
            memory: 56 << 10,
        }]
    }
    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String> {
        let id = self.surfaces.create(title.into(), width, height)?;
        self.wm.borrow_mut().add(self.pid, id, &self.app, title);
        Ok(id)
    }
    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String> {
        self.surfaces.present(id, pixels, damage)
    }
    fn resize(&mut self, id: u32, width: u32, height: u32) -> Result<(), String> {
        self.surfaces.resize(id, width, height)
    }
    fn destroy(&mut self, id: u32) {
        self.surfaces.destroy(id);
        self.wm.borrow_mut().remove(self.pid, id);
    }
    fn started(&mut self, name: &str) {
        self.app = name.into();
    }
    fn wm_windows(&mut self) -> Vec<WindowInfo> {
        self.wm.borrow().list()
    }
    fn wm_focus(&mut self, id: u32) -> Result<(), String> {
        self.wm.borrow_mut().focus(id)
    }
    fn wm_desktop(&mut self) -> Result<u32, String> {
        let (w, h) = sora_host_common::wm::HEADLESS_SCREEN;
        let id = self.surfaces.create("desktop".into(), w, h)?;
        let r = self.wm.borrow_mut().claim_desktop(self.pid, id);
        if r.is_err() {
            self.surfaces.destroy(id);
        }
        r.map(|()| id)
    }
    fn poll(&mut self) -> Option<InputEvent> {
        self.events.pop_front()
    }
    fn initial_cwd(&mut self) -> String {
        self.cwd.clone()
    }
    fn cwd_changed(&mut self, cwd: &str) {
        self.cwd = cwd.to_string();
    }
    fn args(&mut self) -> Vec<String> {
        self.args.clone()
    }
    fn env(&mut self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn monotonic_ns(&mut self) -> u64 {
        self.clock_ns += 1_000_000;
        self.clock_ns
    }
    fn monotonic_resolution_ns(&mut self) -> u64 {
        1_000_000
    }
    fn wall_clock(&mut self) -> (u64, u32) {
        self.wall
    }
    /// splitmix64 — determinístico, **não** seguro (só para testes).
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String> {
        for chunk in buf.chunks_mut(8) {
            self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
    fn term_write(&mut self, text: &str) {
        self.term_output.push_str(text);
    }
    fn term_size(&mut self) -> (u32, u32) {
        (80, 25)
    }
    fn term_read_line(&mut self) -> Option<String> {
        self.term_input.pop_front()
    }
    fn term_read_key(&mut self) -> Option<Key> {
        self.term_keys.pop_front()
    }
    /// Executa o filho com outro `Headless` que herda terminal e pasta pessoal.
    fn proc_run(&mut self, name: &str, args: &[String]) -> Result<(), String> {
        use sora_host_common::proc::{MAX_DEPTH, not_found, too_deep};
        if self.depth + 1 >= MAX_DEPTH {
            return Err(too_deep());
        }
        let Some((manifest, wasm)) = self.apps.get(name).cloned() else {
            return Err(not_found(name));
        };
        let child = Headless {
            args: args.to_vec(),
            env: self.env.clone(),
            term_input: core::mem::take(&mut self.term_input),
            term_keys: core::mem::take(&mut self.term_keys),
            fs: core::mem::take(&mut self.fs),
            apps: self.apps.clone(),
            depth: self.depth + 1,
            child_fuel: self.child_fuel,
            disks: self.disks.clone(),
            net: self.net.clone(),
            ..Headless::default()
        };
        let (r, child) = crate::run_with(&manifest, &wasm, self.child_fuel, child);
        self.term_input = child.term_input;
        self.term_keys = child.term_keys;
        self.fs = child.fs;
        self.term_output.push_str(&child.term_output);
        crate::proc_result(&r, name)
    }
    fn proc_list(&mut self) -> Vec<String> {
        self.apps.keys().cloned().collect()
    }
    fn proc_spawn(&mut self, name: &str, args: &[String], ends: &[u32]) -> Result<u32, String> {
        self.spawn_with(name, args, ends, 0)
    }
    fn proc_spawn_io(
        &mut self,
        name: &str,
        args: &[String],
        ends: &[u32],
        mask: u8,
    ) -> Result<u32, String> {
        self.spawn_with(name, args, ends, mask)
    }
    fn stdio_write(&mut self, fd: u8, data: &[u8]) {
        let end = self.ipc.borrow_mut().stdio_end(self.pid, fd as usize);
        let Some(end) = end else {
            self.term_write(&String::from_utf8_lossy(data));
            return;
        };
        // Sem threads, ninguém esvazia a fila enquanto o app escreve: o que não cabe é descartado.
        for chunk in data.chunks(sora_host_common::ipc::MAX_MSG) {
            let _ = self.ipc.borrow_mut().send(self.pid, end, chunk);
        }
    }
    fn stdio_read(&mut self, block: bool) -> Option<Vec<u8>> {
        let end = self.ipc.borrow_mut().stdio_end(self.pid, 0);
        let Some(end) = end else {
            if !block {
                return Some(Vec::new());
            }
            return self.term_read_line().map(|l| {
                let mut b = l.into_bytes();
                b.push(b'\n');
                b
            });
        };
        let mut r = self.ipc.borrow_mut().try_recv(self.pid, end);
        if matches!(r, Ok(None)) && !self.pending.is_empty() {
            self.run_pending();
            r = self.ipc.borrow_mut().try_recv(self.pid, end);
        }
        match r {
            Ok(Some(b)) => Some(b),
            Ok(None) if !block => Some(Vec::new()),
            // Bloqueando sem ninguém mais para escrever: tratado como fim da entrada.
            _ => None,
        }
    }
    fn proc_wait(&mut self, pid: u32, _timeout_ms: u32) -> Option<Result<(), String>> {
        if self.pending.iter().any(|p| p.id == pid) {
            self.run_pending();
        }
        Some(
            self.finished
                .remove(&pid)
                .unwrap_or_else(|| Err(sora_host_common::ipc::no_child(pid))),
        )
    }
    fn proc_kill(&mut self, job: u32) -> Result<(), String> {
        // Sem threads, um filho que ainda não rodou simplesmente nunca roda.
        if let Some(i) = self.pending.iter().position(|p| p.id == job) {
            let p = self.pending.remove(i);
            self.ipc.borrow_mut().discard(p.ends);
            self.finished
                .insert(job, Err(String::from(sora_host_common::proc::KILLED)));
            return Ok(());
        }
        if self.finished.contains_key(&job) {
            return Ok(());
        }
        Err(sora_host_common::proc::no_process(job))
    }
    fn ipc_channel(&mut self) -> Result<(u32, u32), String> {
        self.ipc.borrow_mut().channel(self.pid)
    }
    fn ipc_send(&mut self, end: u32, msg: &[u8]) -> Result<(), String> {
        self.ipc.borrow_mut().send(self.pid, end, msg)
    }
    fn ipc_recv(&mut self, end: u32, _timeout_ms: u32) -> Result<Option<Vec<u8>>, String> {
        let r = self.ipc.borrow_mut().try_recv(self.pid, end);
        if matches!(r, Ok(None)) && !self.pending.is_empty() {
            self.run_pending();
            return self.ipc.borrow_mut().try_recv(self.pid, end);
        }
        r
    }
    fn ipc_send_grant(&mut self, end: u32, grant: Grant) -> Result<(), String> {
        self.ipc.borrow_mut().send_grant(self.pid, end, grant)
    }
    fn ipc_recv_grant(&mut self, end: u32, _timeout_ms: u32) -> Result<Option<Grant>, String> {
        let r = self.ipc.borrow_mut().try_recv_grant(self.pid, end);
        if matches!(r, Ok(None)) && !self.pending.is_empty() {
            self.run_pending();
            return self.ipc.borrow_mut().try_recv_grant(self.pid, end);
        }
        r
    }
    fn ipc_close(&mut self, end: u32) {
        self.ipc.borrow_mut().close(self.pid, end);
    }
    fn ipc_inherited(&mut self) -> Vec<u32> {
        self.ipc.borrow_mut().inherited(self.pid)
    }
    fn storage_disks(&mut self) -> Vec<DiskInfo> {
        self.disks
            .iter()
            .enumerate()
            .map(|(i, (name, img))| DiskInfo {
                id: i as u32,
                name: name.clone(),
                sectors: img.len() as u64 / SECTOR,
                read_only: true,
            })
            .collect()
    }
    fn storage_read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
        let (_, img) = self.disks.get(disk as usize).ok_or_else(|| no_disk(disk))?;
        check_read(img.len() as u64 / SECTOR, lba, count)?;
        let a = (lba * SECTOR) as usize;
        Ok(img[a..a + count as usize * SECTOR as usize].to_vec())
    }
}

impl Fs for Headless {
    fn read(&mut self, p: &str) -> Result<Vec<u8>, FsError> {
        self.fs.read(p)
    }
    fn write(&mut self, p: &str, d: &[u8]) -> Result<(), FsError> {
        self.fs.write(p, d)
    }
    fn list(&mut self, p: &str) -> Result<Vec<Entry>, FsError> {
        self.fs.list(p)
    }
    fn mkdir(&mut self, p: &str) -> Result<(), FsError> {
        self.fs.mkdir(p)
    }
    fn remove(&mut self, p: &str) -> Result<(), FsError> {
        self.fs.remove(p)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        self.fs.rename(from, to)
    }
}
