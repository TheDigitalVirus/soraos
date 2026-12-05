//! Fuzzing dos parsers do SORAOS (fase C10f).
//!
//! Tudo que o kernel lê de fora passa por aqui com entradas corrompidas:
//! discos (FAT32, ext2/4, NTFS, tabelas de partição), o índice da `sysimg`, o
//! carregador ELF, o manifesto dos apps, o formato `wire` (o que um processo
//! de ring 3 entrega ao kernel), a extração de componentes WASM, relatórios
//! HID e as tabelas de IPC e de janelas.
//!
//! Sem libFuzzer: mutação **determinística** de entradas válidas (uma semente
//! + o número da iteração reproduzem qualquer achado), então roda no `cargo
//! test` de qualquer máquina. Um achado é:
//! - **pânico** (no kernel derrubaria o sistema): índice fora, overflow
//!   aritmético (perfil `fuzz`/testes têm `overflow-checks`), `unwrap`...;
//! - **alocação gigante** (> [`ALLOC_LIMIT`]): no kernel, falha de alocação é
//!   pânico — o tamanho veio de um campo do disco;
//! - **travamento**: uma iteração passa de [`HANG_SECS`] (laço infinito em
//!   estrutura cíclica, por exemplo).
//!
//! O ELF e o índice da `sysimg` são os arquivos do próprio kernel, incluídos
//! com `#[path]` (os dois não dependem de nada do kernel).
//!
//! Uso: `cargo run -p sora-fuzz --profile fuzz -- [alvo|all] [iterações] [semente]`
//! (ou `cargo xtask fuzz`). Ver `docs/testing.md`.

extern crate alloc;

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

// --- código do kernel ----------------------------------------------------------

/// Índice da `sysimg` (o mesmo arquivo do kernel).
#[path = "../../core/kernel/src/fs/sysimg_index.rs"]
pub mod sysimg_index;

/// Carregador ELF dos processos (o mesmo arquivo do kernel). Usa
/// `super::{Image, USER_CODE, USER_HEAP_START}`, definidos abaixo com os
/// mesmos valores do kernel (conferidos no teste `kernel_constants`).
#[path = "../../core/kernel/src/process/elf.rs"]
pub mod elf;

pub const USER_CODE: u64 = 0x0000_0080_0000_0000;
pub const USER_HEAP_START: u64 = 0x0000_00A0_0000_0000;

/// Igual a `process::Image` do kernel.
#[allow(dead_code)]
pub struct Image {
    pub bytes: Vec<u8>,
    pub writable: Vec<bool>,
    pub exec: Vec<bool>,
    pub entry: u64,
    pub stack_size: u64,
}

// --- guardas: alocação gigante e travamento ------------------------------------

/// Maior alocação aceita de uma vez. O heap do kernel tem 16–40 MiB: um
/// pedido acima disto lá seria pânico.
pub const ALLOC_LIMIT: usize = 64 * 1024 * 1024;
/// Uma iteração mais longa que isto é tratada como travamento.
pub const HANG_SECS: u64 = 20;

struct Guard;

/// Alvo, semente e iteração em andamento (para as mensagens de achado).
static CTX_TARGET: AtomicU64 = AtomicU64::new(u64::MAX);
static CTX_SEED: AtomicU64 = AtomicU64::new(0);
static CTX_ITER: AtomicU64 = AtomicU64::new(0);
static HEARTBEAT: AtomicU64 = AtomicU64::new(0);
static WATCHDOG: AtomicBool = AtomicBool::new(false);
// `ACCEPTED`: iterações em que a entrada mutada ainda foi aceita (montou,
// carregou, decodificou) — mede se a mutação chega fundo nos parsers.
thread_local! {
    static ACCEPTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Mensagem do último pânico desta thread (os testes rodam em paralelo).
    static LAST_PANIC: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn accepted() {
    ACCEPTED.with(|a| a.set(a.get() + 1));
}

fn context_line() -> (&'static str, u64, u64) {
    let t = CTX_TARGET.load(Ordering::Relaxed);
    let name = Target::ALL.get(t as usize).map_or("?", |t| t.name());
    (
        name,
        CTX_SEED.load(Ordering::Relaxed),
        CTX_ITER.load(Ordering::Relaxed),
    )
}

// SAFETY: delega ao alocador do sistema; só recusa pedidos gigantes.
unsafe impl std::alloc::GlobalAlloc for Guard {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        if layout.size() > ALLOC_LIMIT {
            big_alloc(layout.size());
        }
        // SAFETY: contrato de `GlobalAlloc`, repassado.
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: idem.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        if layout.size() > ALLOC_LIMIT {
            big_alloc(layout.size());
        }
        // SAFETY: idem.
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        if new_size > ALLOC_LIMIT {
            big_alloc(new_size);
        }
        // SAFETY: idem.
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Guard = Guard;

/// Alocação gigante: imprime o contexto (sem alocar) e aborta.
fn big_alloc(size: usize) -> ! {
    use std::io::Write;
    let (t, seed, iter) = context_line();
    let _ = writeln!(
        std::io::stderr(),
        "\nACHADO alocação de {size} bytes (> {ALLOC_LIMIT}) — alvo {t}, semente {seed}, iteração {iter}\n\
         reproduzir: cargo run -p sora-fuzz --profile fuzz -- {t} {} {seed}",
        iter + 1
    );
    std::process::abort();
}

/// Vigia de travamento: se a iteração não avança por `HANG_SECS`, aborta.
fn start_watchdog() {
    if WATCHDOG.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let mut last = HEARTBEAT.load(Ordering::Relaxed);
        let mut since = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = HEARTBEAT.load(Ordering::Relaxed);
            if now != last {
                last = now;
                since = Instant::now();
            } else if since.elapsed() > Duration::from_secs(HANG_SECS)
                && CTX_TARGET.load(Ordering::Relaxed) != u64::MAX
            {
                let (t, seed, iter) = context_line();
                eprintln!(
                    "\nACHADO travamento (> {HANG_SECS} s) — alvo {t}, semente {seed}, iteração {iter}\n\
                     reproduzir: cargo run -p sora-fuzz --profile fuzz -- {t} {} {seed}",
                    iter + 1
                );
                std::process::abort();
            }
        }
    });
}

// --- aleatoriedade e mutação ---------------------------------------------------

/// xorshift64* (determinístico, sem dependências).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64, iter: u64) -> Self {
        // splitmix64 da semente e da iteração: cada iteração é independente.
        let mut z = seed ^ iter.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self((z ^ (z >> 31)) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }
}

const INTERESTING: [u64; 18] = [
    0,
    1,
    2,
    7,
    8,
    0x7F,
    0x80,
    0xFF,
    0x100,
    0x200,
    0x1000,
    0x7FFF,
    0x8000,
    0xFFFF,
    0x7FFF_FFFF,
    0x8000_0000,
    0xFFFF_FFFF,
    u64::MAX,
];

/// Algo que se pode corromper byte a byte.
pub trait Bytes {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn get(&self, at: usize) -> u8;
    fn set(&mut self, at: usize, v: u8);
}

impl Bytes for Vec<u8> {
    fn len(&self) -> usize {
        Vec::len(self)
    }
    fn get(&self, at: usize) -> u8 {
        self[at]
    }
    fn set(&mut self, at: usize, v: u8) {
        self[at] = v;
    }
}

/// Aplica de 1 a 8 mutações (às vezes até 48). `hot`: setores de 512 B onde
/// ficam os metadados (o que não é zero na imagem original), preferidos.
pub fn mutate(rng: &mut Rng, data: &mut impl Bytes, hot: &[usize]) {
    let len = data.len();
    if len == 0 {
        return;
    }
    let count = if rng.chance(10) {
        8 + rng.below(40)
    } else {
        1 + rng.below(8)
    };
    for _ in 0..count {
        let at = if !hot.is_empty() && rng.chance(85) {
            (hot[rng.below(hot.len())] * 512 + rng.below(512)).min(len - 1)
        } else {
            rng.below(len)
        };
        match rng.below(7) {
            0 => {
                let v = data.get(at) ^ (1 << rng.below(8));
                data.set(at, v);
            }
            1 => data.set(at, rng.next_u64() as u8),
            2 => data.set(at, INTERESTING[rng.below(INTERESTING.len())] as u8),
            // Inteiro "interessante" de 2, 4 ou 8 bytes (little-endian).
            3 | 4 => {
                let width = [2, 4, 8][rng.below(3)];
                let mut v = INTERESTING[rng.below(INTERESTING.len())];
                if rng.chance(30) {
                    v = v.wrapping_add(rng.below(5) as u64).wrapping_sub(2);
                }
                for i in 0..width {
                    if at + i < len {
                        data.set(at + i, (v >> (8 * i)) as u8);
                    }
                }
            }
            // Copia um pedaço de outro lugar (repete estruturas).
            5 => {
                let n = 1 + rng.below(64);
                let from = rng.below(len);
                for i in 0..n {
                    if at + i < len && from + i < len {
                        let v = data.get(from + i);
                        data.set(at + i, v);
                    }
                }
            }
            _ => {
                let n = 1 + rng.below(32);
                for i in 0..n.min(len - at) {
                    data.set(at + i, 0);
                }
            }
        }
    }
}

/// Setores não nulos (os "quentes") de uma imagem.
pub fn hot_sectors(img: &[u8]) -> Vec<usize> {
    img.chunks(512)
        .enumerate()
        .filter(|(_, s)| s.iter().any(|&b| b != 0))
        .map(|(i, _)| i)
        .collect()
}

/// Leitura ou escrita além do fim da imagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange;

/// Imagem de disco copiada sob demanda: as mutações e as escritas do sistema
/// de arquivos vão para setores copiados, a original não muda.
pub struct Overlay<'a> {
    base: &'a [u8],
    over: HashMap<usize, Box<[u8; 512]>>,
}

impl<'a> Overlay<'a> {
    pub fn new(base: &'a [u8]) -> Self {
        Self {
            base,
            over: HashMap::new(),
        }
    }
    fn sector_mut(&mut self, s: usize) -> &mut [u8; 512] {
        let base = self.base;
        self.over.entry(s).or_insert_with(|| {
            let mut b = Box::new([0u8; 512]);
            let from = s * 512;
            let n = base.len().saturating_sub(from).min(512);
            b[..n].copy_from_slice(&base[from..from + n]);
            b
        })
    }
    pub fn sectors(&self) -> u64 {
        (self.base.len() / 512) as u64
    }
    /// Lê `buf.len()` bytes a partir do setor `lba` (erro além do fim).
    pub fn read(&self, lba: u64, buf: &mut [u8]) -> Result<(), OutOfRange> {
        let start = usize::try_from(lba).map_err(|_| OutOfRange)?;
        let first = start.checked_mul(512).ok_or(OutOfRange)?;
        let end = first.checked_add(buf.len()).ok_or(OutOfRange)?;
        if end > self.base.len() {
            return Err(OutOfRange);
        }
        for (i, chunk) in buf.chunks_mut(512).enumerate() {
            let s = start + i;
            let src: &[u8] = match self.over.get(&s) {
                Some(b) => &b[..],
                None => &self.base[s * 512..(s * 512 + 512).min(self.base.len())],
            };
            chunk.copy_from_slice(&src[..chunk.len()]);
        }
        Ok(())
    }
    pub fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), OutOfRange> {
        let start = usize::try_from(lba).map_err(|_| OutOfRange)?;
        let end = start
            .checked_mul(512)
            .and_then(|f| f.checked_add(buf.len()))
            .ok_or(OutOfRange)?;
        if end > self.base.len() {
            return Err(OutOfRange);
        }
        for (i, chunk) in buf.chunks(512).enumerate() {
            self.sector_mut(start + i)[..chunk.len()].copy_from_slice(chunk);
        }
        Ok(())
    }
}

impl Bytes for Overlay<'_> {
    fn len(&self) -> usize {
        self.base.len()
    }
    fn get(&self, at: usize) -> u8 {
        match self.over.get(&(at / 512)) {
            Some(b) => b[at % 512],
            None => self.base[at],
        }
    }
    fn set(&mut self, at: usize, v: u8) {
        self.sector_mut(at / 512)[at % 512] = v;
    }
}

/// Visão de uma partição (a partir do setor `start`) de um [`Overlay`].
pub struct Part<'a, 'b> {
    pub disk: &'b mut Overlay<'a>,
    pub start: u64,
}

impl Part<'_, '_> {
    fn lba(&self, lba: u64) -> Result<u64, OutOfRange> {
        lba.checked_add(self.start).ok_or(OutOfRange)
    }
}

impl sora_fat32::BlockDevice for Part<'_, '_> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_fat32::IoError> {
        let lba = self.lba(lba).map_err(|_| sora_fat32::IoError)?;
        self.disk.read(lba, buf).map_err(|_| sora_fat32::IoError)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), sora_fat32::IoError> {
        let lba = self.lba(lba).map_err(|_| sora_fat32::IoError)?;
        self.disk.write(lba, buf).map_err(|_| sora_fat32::IoError)
    }
    fn sectors(&self) -> u64 {
        self.disk.sectors().saturating_sub(self.start)
    }
}

impl sora_ext4::SectorReader for Part<'_, '_> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ext4::IoError> {
        let lba = self.lba(lba).map_err(|_| sora_ext4::IoError)?;
        self.disk.read(lba, buf).map_err(|_| sora_ext4::IoError)
    }
}

impl sora_ntfs::SectorReader for Part<'_, '_> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ntfs::IoError> {
        let lba = self.lba(lba).map_err(|_| sora_ntfs::IoError)?;
        self.disk.read(lba, buf).map_err(|_| sora_ntfs::IoError)
    }
}

// --- alvos -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Fat32,
    Ext4,
    Ext2,
    Ntfs,
    Parts,
    Sysimg,
    Elf,
    Manifest,
    Wire,
    Wasm,
    Keys,
    Ipc,
    Wm,
}

impl Target {
    pub const ALL: [Target; 13] = [
        Target::Fat32,
        Target::Ext4,
        Target::Ext2,
        Target::Ntfs,
        Target::Parts,
        Target::Sysimg,
        Target::Elf,
        Target::Manifest,
        Target::Wire,
        Target::Wasm,
        Target::Keys,
        Target::Ipc,
        Target::Wm,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Target::Fat32 => "fat32",
            Target::Ext4 => "ext4",
            Target::Ext2 => "ext2",
            Target::Ntfs => "ntfs",
            Target::Parts => "parts",
            Target::Sysimg => "sysimg",
            Target::Elf => "elf",
            Target::Manifest => "manifest",
            Target::Wire => "wire",
            Target::Wasm => "wasm",
            Target::Keys => "keys",
            Target::Ipc => "ipc",
            Target::Wm => "wm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|t| t.name() == s)
    }

    fn index(self) -> u64 {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(0) as u64
    }
}

fn gunzip(gz: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut out)
        .expect("fixture gz válida");
    out
}

// --- sementes ----------------------------------------------------------------

/// Entradas válidas de cada alvo (montadas uma vez).
pub struct Seeds {
    fat32: Vec<u8>,
    fat32_hot: Vec<usize>,
    ext4: Vec<u8>,
    ext4_hot: Vec<usize>,
    ext2: Vec<u8>,
    ext2_hot: Vec<usize>,
    ntfs: Vec<u8>,
    ntfs_hot: Vec<usize>,
    parts: Vec<u8>,
    parts_hot: Vec<usize>,
    sysimg: (Vec<u8>, u32),
    elf: Vec<Vec<u8>>,
    manifests: Vec<&'static str>,
    wire_inputs: Vec<Vec<u8>>,
    wire_outcomes: Vec<Vec<u8>>,
    wasm: Vec<Vec<u8>>,
}

impl Seeds {
    pub fn new() -> Self {
        let fat32 = sora_fat32::testimg::rescue_image();
        let ext4 = gunzip(include_bytes!("../../core/ext4/fixtures/ext4.img.gz"));
        let ext2 = gunzip(include_bytes!("../../core/ext4/fixtures/ext2.img.gz"));
        let ntfs = gunzip(include_bytes!("../../core/ntfs/fixtures/ntfs.img.gz"));
        let parts = sora_parts::conformance_image();
        let mut elf = vec![synthetic_elf(false), synthetic_elf(true)];
        if let Some(real) = std::env::var_os("SORA_FUZZ_ELF").and_then(|p| std::fs::read(p).ok()) {
            elf.push(real);
        }
        Self {
            fat32_hot: hot_sectors(&fat32),
            fat32,
            ext4_hot: hot_sectors(&ext4),
            ext4,
            ext2_hot: hot_sectors(&ext2),
            ext2,
            ntfs_hot: hot_sectors(&ntfs),
            ntfs,
            parts_hot: hot_sectors(&parts),
            parts,
            sysimg: synthetic_index(),
            elf,
            manifests: vec![
                include_str!("../../apps/desktop/app.toml"),
                include_str!("../../apps/shell/app.toml"),
                include_str!("../../apps/rescue/app.toml"),
                include_str!("../../apps/hello/app.toml"),
                "name = \"x\"\nversion = \"1.0.0\"\nabi = \"0.2.0\"\ncapabilities = [\"log\", \"gfx\", \"ipc\"]\n",
            ],
            wire_inputs: wire_inputs(),
            wire_outcomes: wire_outcomes(),
            wasm: vec![core_module(), component(&core_module())],
        }
    }
}

impl Default for Seeds {
    fn default() -> Self {
        Self::new()
    }
}

/// Índice de `sysimg` como o `xtask sysimg` gera (sem o cabeçalho).
fn synthetic_index() -> (Vec<u8>, u32) {
    let files = [
        "/apps/hello/app.toml",
        "/apps/hello/hello.wasm",
        "/bin/appvm",
        "/etc/motd",
        "/etc/version",
        "/conformance/a0/hello.wasm",
    ];
    let mut index = Vec::new();
    for (i, path) in files.iter().enumerate() {
        index.extend_from_slice(&(path.len() as u16).to_le_bytes());
        index.extend_from_slice(path.as_bytes());
        index.extend_from_slice(&(4096 + i as u64 * 512).to_le_bytes());
        index.extend_from_slice(&(100 + i as u64).to_le_bytes());
        index.extend_from_slice(&[i as u8; 32]);
    }
    (index, files.len() as u32)
}

/// ELF64 PIE estático mínimo: código (R+X), dados (R+W) com uma realocação
/// relativa e a seção dinâmica (RELA ou RELR).
fn synthetic_elf(relr: bool) -> Vec<u8> {
    const PH: usize = 64;
    const PHNUM: usize = 3;
    let code_off = 0x1000usize;
    let data_off = 0x2000usize;
    let mut f = vec![0u8; 0x3000];
    f[..4].copy_from_slice(b"\x7fELF");
    f[4] = 2; // 64 bits
    f[5] = 1; // little-endian
    f[6] = 1;
    f[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    f[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86-64
    f[24..32].copy_from_slice(&(code_off as u64).to_le_bytes()); // entrada
    f[32..40].copy_from_slice(&(PH as u64).to_le_bytes());
    f[52..54].copy_from_slice(&64u16.to_le_bytes());
    f[54..56].copy_from_slice(&56u16.to_le_bytes());
    f[56..58].copy_from_slice(&(PHNUM as u16).to_le_bytes());
    let mut ph = |i: usize, kind: u32, flags: u32, off: usize, size: usize| {
        let p = PH + i * 56;
        f[p..p + 4].copy_from_slice(&kind.to_le_bytes());
        f[p + 4..p + 8].copy_from_slice(&flags.to_le_bytes());
        for at in [8, 16, 24] {
            f[p + at..p + at + 8].copy_from_slice(&(off as u64).to_le_bytes());
        }
        f[p + 32..p + 40].copy_from_slice(&(size as u64).to_le_bytes());
        f[p + 40..p + 48].copy_from_slice(&(size as u64).to_le_bytes());
        f[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
    };
    ph(0, 1, 5, code_off, 0x10); // PT_LOAD R+X
    ph(1, 1, 6, data_off, 0x1000); // PT_LOAD R+W
    ph(2, 2, 6, data_off + 0x100, 0x60); // PT_DYNAMIC
    f[code_off] = 0xC3; // ret
    // Ponteiro a realocar em data_off (valor = deslocamento do código).
    f[data_off..data_off + 8].copy_from_slice(&(code_off as u64).to_le_bytes());
    let dynamic = data_off + 0x100;
    let reloc = data_off + 0x200;
    let mut dt = |i: usize, tag: u64, val: u64| {
        let at = dynamic + i * 16;
        f[at..at + 8].copy_from_slice(&tag.to_le_bytes());
        f[at + 8..at + 16].copy_from_slice(&val.to_le_bytes());
    };
    if relr {
        dt(0, 36, reloc as u64); // DT_RELR
        dt(1, 35, 16); // DT_RELRSZ
        dt(2, 0, 0);
        // endereço + bitmap (o bit 1 cobre data_off + 8).
        f[reloc..reloc + 8].copy_from_slice(&(data_off as u64).to_le_bytes());
        f[reloc + 8..reloc + 16].copy_from_slice(&0b11u64.to_le_bytes());
    } else {
        dt(0, 7, reloc as u64); // DT_RELA
        dt(1, 8, 24); // DT_RELASZ
        dt(2, 9, 24); // DT_RELAENT
        dt(3, 0, 0);
        f[reloc..reloc + 8].copy_from_slice(&(data_off as u64).to_le_bytes());
        f[reloc + 8..reloc + 16].copy_from_slice(&8u64.to_le_bytes()); // R_X86_64_RELATIVE
        f[reloc + 16..reloc + 24].copy_from_slice(&(code_off as u64).to_le_bytes());
    }
    f
}

fn wire_inputs() -> Vec<Vec<u8>> {
    use sora_appvm::wire::encode_input;
    vec![
        encode_input("name = \"x\"", 42, &[], b"\0asm\x01\0\0\0"),
        encode_input(
            "name = \"cat\"\nabi = \"0.2.0\"",
            1_000_000,
            &["a.txt".into(), "olá".into()],
            &core_module(),
        ),
    ]
}

fn wire_outcomes() -> Vec<Vec<u8>> {
    use sora_appvm::wire::{Outcome, encode_outcome};
    use sora_appvm::{Level, LoadError, Report, Status};
    let ok = |status: Status| Outcome {
        result: Ok(Report {
            status,
            logs: vec![(Level::Info, "olá".into()), (Level::Error, "x".into())],
            fuel_used: 77,
        }),
        started: 1,
        finished: 9,
        ring: 3,
    };
    vec![
        encode_outcome(&ok(Status::Ok)),
        encode_outcome(&ok(Status::AppError("boom".into()))),
        encode_outcome(&ok(Status::CapabilityDenied("log"))),
        encode_outcome(&ok(Status::Trap("unreachable".into()))),
        encode_outcome(&Outcome {
            result: Err(LoadError::Invalid("ruim".into())),
            started: 0,
            finished: 0,
            ring: 3,
        }),
    ]
}

/// Módulo WASM core mínimo que exporta `run`.
fn core_module() -> Vec<u8> {
    let mut m = b"\0asm\x01\0\0\0".to_vec();
    m.extend_from_slice(&[1, 4, 1, 0x60, 0, 0]); // tipos: () -> ()
    m.extend_from_slice(&[3, 2, 1, 0]); // funções
    m.extend_from_slice(&[7, 7, 1, 3, b'r', b'u', b'n', 0, 0]); // export "run"
    m.extend_from_slice(&[10, 4, 1, 2, 0, 0x0b]); // código
    m
}

/// Componente com o módulo core dentro (seção 1).
fn component(module: &[u8]) -> Vec<u8> {
    let mut c = b"\0asm\x0d\0\x01\0".to_vec();
    c.push(1);
    let mut n = module.len();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            c.push(b);
            break;
        }
        c.push(b | 0x80);
    }
    c.extend_from_slice(module);
    c
}

// --- execução de cada alvo -----------------------------------------------------

/// Limites do passeio pelos sistemas de arquivos.
const MAX_DEPTH: usize = 6;
const MAX_VISITS: usize = 200;
const MAX_READ: u64 = 1 << 20;

fn small(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut v = seed.to_vec();
    mutate(rng, &mut v, &[]);
    if rng.chance(15) && !v.is_empty() {
        let n = rng.below(v.len());
        v.truncate(n);
    }
    if rng.chance(5) {
        let extra = rng.below(64);
        v.extend((0..extra).map(|_| rng.next_u64() as u8));
    }
    v
}

fn run_fat32(rng: &mut Rng, s: &Seeds) {
    let mut disk = Overlay::new(&s.fat32);
    mutate(rng, &mut disk, &s.fat32_hot);
    let start = sora_fat32::testimg::PART_START;
    let Ok(mut fs) = sora_fat32::Fat32::mount(Part {
        disk: &mut disk,
        start,
    }) else {
        return;
    };
    accepted();
    let _ = fs.label().len();
    let mut visits = 0;
    let mut stack = vec![(String::from("/"), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(list) = fs.list(&dir) else { continue };
        for e in list {
            visits += 1;
            if visits > MAX_VISITS {
                break;
            }
            let path = if dir == "/" {
                format!("/{}", e.name)
            } else {
                format!("{dir}/{}", e.name)
            };
            if e.is_dir {
                if depth < MAX_DEPTH && e.name != "." && e.name != ".." {
                    stack.push((path, depth + 1));
                }
            } else {
                let _ = fs.read_file(&path);
                let _ = fs.exists(&path);
            }
        }
    }
    // Escritas num volume corrompido (o /data do kernel é FAT32).
    if rng.chance(50) {
        let _ = fs.write_file("/fuzz.txt", b"fuzz");
        let _ = fs.mkdir("/fz");
        let _ = fs.write_file("/fz/a.bin", &vec![7u8; rng.below(9000)]);
        let _ = fs.set_long_name("/fuzz.txt", "Nome Longo do Fuzzer.txt");
        let _ = fs.remove("/fuzz.txt");
        let _ = fs.free_clusters();
    }
}

fn run_ext(rng: &mut Rng, img: &[u8], hot: &[usize]) {
    let mut disk = Overlay::new(img);
    mutate(rng, &mut disk, hot);
    let Ok(mut fs) = sora_ext4::Ext4::mount(Part {
        disk: &mut disk,
        start: 0,
    }) else {
        return;
    };
    accepted();
    let _ = (fs.label().len(), fs.block_size(), fs.needs_recovery());
    let mut visits = 0;
    let mut stack = vec![(String::from("/"), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(list) = fs.list(&dir) else { continue };
        for e in list {
            visits += 1;
            if visits > MAX_VISITS {
                break;
            }
            let path = if dir == "/" {
                format!("/{}", e.name)
            } else {
                format!("{dir}/{}", e.name)
            };
            match e.kind {
                sora_ext4::Kind::Dir => {
                    if depth < MAX_DEPTH && e.name != "." && e.name != ".." {
                        stack.push((path, depth + 1));
                    }
                }
                sora_ext4::Kind::Symlink => {
                    let _ = fs.read_link(&path);
                }
                _ => {
                    let _ = fs.read_file(&path, MAX_READ);
                }
            }
        }
    }
}

fn run_ntfs(rng: &mut Rng, s: &Seeds) {
    let mut disk = Overlay::new(&s.ntfs);
    mutate(rng, &mut disk, &s.ntfs_hot);
    let Ok(mut fs) = sora_ntfs::Ntfs::mount(Part {
        disk: &mut disk,
        start: 0,
    }) else {
        return;
    };
    accepted();
    let _ = (fs.label().len(), fs.cluster_size());
    let mut visits = 0;
    let mut stack = vec![(String::from("/"), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let _ = fs.file_names(&dir);
        let Ok(list) = fs.list(&dir) else { continue };
        for e in list {
            visits += 1;
            if visits > MAX_VISITS {
                break;
            }
            let path = if dir == "/" {
                format!("/{}", e.name)
            } else {
                format!("{dir}/{}", e.name)
            };
            if e.is_dir {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else {
                let _ = fs.read_file(&path, MAX_READ);
            }
        }
    }
}

fn run_parts(rng: &mut Rng, s: &Seeds) {
    let mut disk = Overlay::new(&s.parts);
    mutate(rng, &mut disk, &s.parts_hot);
    let sectors = if rng.chance(10) {
        rng.next_u64() % (disk.sectors() * 2 + 1)
    } else {
        disk.sectors()
    };
    let r = sora_parts::read_table(sectors, |lba, n| {
        let len = (n as usize).checked_mul(512).ok_or("n grande")?;
        if len > 1 << 20 {
            return Err("leitura grande demais".into());
        }
        let mut buf = vec![0u8; len];
        disk.read(lba, &mut buf)
            .map_err(|_| String::from("além do fim"))?;
        Ok(buf)
    });
    if matches!(
        r,
        Ok(sora_parts::Table::Gpt { .. } | sora_parts::Table::Mbr(_))
    ) {
        accepted();
    }
}

fn run_sysimg(rng: &mut Rng, s: &Seeds) {
    let (index, count) = &s.sysimg;
    let raw = small(rng, index);
    let count = match rng.below(10) {
        0 => rng.next_u64() as u32,
        1 => count.wrapping_add(rng.below(3) as u32).wrapping_sub(1),
        2 => u32::MAX,
        _ => *count,
    };
    if let Ok(entries) = sysimg_index::parse_index(&raw, count) {
        accepted();
        for e in &entries {
            let _ = (e.path.len(), e.offset, e.len, e.hash[0]);
        }
    }
}

fn run_elf(rng: &mut Rng, s: &Seeds) {
    let seed = &s.elf[rng.below(s.elf.len())];
    let hot: Vec<usize> = (0..seed.len().div_ceil(512).min(8)).collect();
    let mut f = seed.clone();
    mutate(rng, &mut f, &hot);
    if rng.chance(10) && !f.is_empty() {
        let n = rng.below(f.len());
        f.truncate(n);
    }
    if let Ok(img) = elf::load(&f, 64 * 1024) {
        accepted();
        assert_eq!(img.writable.len(), img.exec.len());
        assert_eq!(img.bytes.len(), img.writable.len() * 4096);
        assert!(img.entry >= USER_CODE);
        assert!(!img.writable.iter().zip(&img.exec).any(|(&w, &x)| w && x));
    }
}

/// Pedaços de TOML para mutar o manifesto sem destruir a sintaxe toda.
const TOML_TOKENS: [&str; 22] = [
    "name",
    "version",
    "abi",
    "capabilities",
    " = ",
    "\"",
    "[",
    "]",
    ", ",
    "\n",
    "#",
    "\"log\"",
    "\"gfx\"",
    "\"ipc\"",
    "\"wm\"",
    "\"proc\"",
    "\"0.2.0\"",
    "\"9.9.9\"",
    "\"\"",
    "\\u0000",
    "'",
    "[[x]]",
];

fn run_manifest(rng: &mut Rng, s: &Seeds) {
    let seed = s.manifests[rng.below(s.manifests.len())];
    let bytes = if rng.chance(60) {
        // Troca/insere pedaços de TOML em limites de caractere.
        let mut text = String::from(seed);
        for _ in 0..1 + rng.below(3) {
            let mut at = rng.below(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            let tok = if rng.chance(5) {
                "x".repeat(rng.below(5000))
            } else {
                TOML_TOKENS[rng.below(TOML_TOKENS.len())].to_string()
            };
            if rng.chance(50) {
                let mut end = (at + rng.below(12)).min(text.len());
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.replace_range(at..end.max(at), &tok);
            } else {
                text.insert_str(at, &tok);
            }
        }
        text.into_bytes()
    } else {
        small(rng, seed.as_bytes())
    };
    let text = String::from_utf8_lossy(&bytes);
    if let Ok(m) = sora_host_common::Manifest::parse(&text) {
        accepted();
        // O que o kernel faz com um manifesto aceito: reescreve e relê.
        let again = sora_host_common::Manifest::parse(&m.to_toml());
        assert!(again.is_ok(), "manifesto aceito não sobrevive ao to_toml");
    }
}

fn run_wire(rng: &mut Rng, s: &Seeds) {
    if rng.chance(50) {
        let seed = &s.wire_inputs[rng.below(s.wire_inputs.len())];
        let buf = small(rng, seed);
        if let Some(i) = sora_appvm::wire::decode_input(&buf) {
            accepted();
            let _ = (i.manifest_toml.len(), i.fuel, i.args.len(), i.wasm.len());
        }
    } else {
        let seed = &s.wire_outcomes[rng.below(s.wire_outcomes.len())];
        let buf = small(rng, seed);
        if let Some(o) = sora_appvm::wire::decode_outcome(&buf) {
            accepted();
            // Ida e volta: o que decodifica tem de reencodificar igual.
            assert_eq!(sora_appvm::wire::encode_outcome(&o), buf);
        }
    }
}

fn run_wasm(rng: &mut Rng, s: &Seeds) {
    let seed = &s.wasm[rng.below(s.wasm.len())];
    let buf = small(rng, seed);
    if let Ok(m) = sora_appvm::main_module(&buf) {
        accepted();
        assert!(m.len() <= buf.len());
    }
}

fn run_keys(rng: &mut Rng, _s: &Seeds) {
    use sora_host_common::keys;
    let mut prev = [0u8; 8];
    let mut cur = [0u8; 8];
    for b in prev.iter_mut().chain(cur.iter_mut()) {
        *b = if rng.chance(50) {
            0
        } else {
            rng.next_u64() as u8
        };
    }
    for (_, hid) in keys::hid_boot_diff(&prev, &cur) {
        let _ = keys::from_hid(hid, rng.chance(50), rng.chance(50));
        let _ = keys::to_char(hid, rng.chance(50));
    }
    let script: String = (0..rng.below(40))
        .map(|_| {
            let set = b"<>abc ENTERBACKSPACE^-+lefthomex\\";
            set[rng.below(set.len())] as char
        })
        .collect();
    let _ = keys::parse_script(&script);
    accepted();
}

fn run_ipc(rng: &mut Rng, _s: &Seeds) {
    use sora_host_common::ipc::{Hub, MAX_ENDS, MAX_MSG};
    let mut hub = Hub::new();
    let mut parked = Vec::new();
    let pid = |rng: &mut Rng| 1 + rng.below(4) as u64;
    let handle = |rng: &mut Rng| {
        if rng.chance(80) {
            rng.below(MAX_ENDS + 4) as u32
        } else {
            rng.next_u64() as u32
        }
    };
    for _ in 0..200 {
        match rng.below(9) {
            0 => {
                let p = pid(rng);
                hub.add_process(p, Vec::new());
            }
            1 | 2 => {
                let _ = hub.channel(pid(rng));
            }
            3 => {
                let len = if rng.chance(5) {
                    MAX_MSG + rng.below(3)
                } else {
                    rng.below(64)
                };
                let (p, h) = (pid(rng), handle(rng));
                let _ = hub.send(p, h, &vec![1u8; len]);
            }
            4 => {
                let (p, h) = (pid(rng), handle(rng));
                let _ = hub.try_recv(p, h);
            }
            5 => {
                let (p, h) = (pid(rng), handle(rng));
                hub.close(p, h);
            }
            6 => {
                let p = pid(rng);
                let hs: Vec<u32> = (0..rng.below(6)).map(|_| handle(rng)).collect();
                if let Ok(d) = hub.detach(p, &hs) {
                    parked.push(d);
                }
            }
            7 => {
                if let Some(d) = parked.pop() {
                    if rng.chance(50) {
                        let p = pid(rng);
                        hub.add_process(p, d);
                        let _ = hub.inherited(p);
                    } else {
                        hub.discard(d);
                    }
                }
            }
            _ => hub.remove_process(pid(rng)),
        }
    }
    accepted();
}

fn run_wm(rng: &mut Rng, _s: &Seeds) {
    let mut reg = sora_host_common::wm::Registry::new();
    let mut ids = Vec::new();
    for _ in 0..200 {
        let owner = 1 + rng.below(4) as u64;
        let surface = rng.below(4) as u32;
        match rng.below(7) {
            0 | 1 => ids.push(reg.add(owner, surface, "app", "título")),
            2 => reg.remove(owner, surface),
            3 => reg.remove_owner(owner),
            4 => {
                let id = if rng.chance(70) && !ids.is_empty() {
                    ids[rng.below(ids.len())]
                } else {
                    rng.next_u64() as u32
                };
                let _ = reg.focus(id);
            }
            5 => {
                let _ = reg.claim_desktop(owner, surface);
            }
            _ => {
                let _ = (reg.list().len(), reg.focused());
            }
        }
    }
    accepted();
}

/// Uma iteração de `target` (determinística por `seed` + `iter`).
pub fn one(target: Target, seeds: &Seeds, seed: u64, iter: u64) {
    let mut rng = Rng::new(
        seed ^ target.index().wrapping_mul(0xA24B_AED4_963E_E407),
        iter,
    );
    match target {
        Target::Fat32 => run_fat32(&mut rng, seeds),
        Target::Ext4 => run_ext(&mut rng, &seeds.ext4, &seeds.ext4_hot),
        Target::Ext2 => run_ext(&mut rng, &seeds.ext2, &seeds.ext2_hot),
        Target::Ntfs => run_ntfs(&mut rng, seeds),
        Target::Parts => run_parts(&mut rng, seeds),
        Target::Sysimg => run_sysimg(&mut rng, seeds),
        Target::Elf => run_elf(&mut rng, seeds),
        Target::Manifest => run_manifest(&mut rng, seeds),
        Target::Wire => run_wire(&mut rng, seeds),
        Target::Wasm => run_wasm(&mut rng, seeds),
        Target::Keys => run_keys(&mut rng, seeds),
        Target::Ipc => run_ipc(&mut rng, seeds),
        Target::Wm => run_wm(&mut rng, seeds),
    }
}

/// Um pânico encontrado.
#[derive(Debug, Clone)]
pub struct Finding {
    pub target: &'static str,
    pub seed: u64,
    pub iter: u64,
    pub message: String,
}

/// Resultado de [`run`].
#[derive(Debug, Default)]
pub struct Summary {
    pub iterations: u64,
    /// Iterações cuja entrada mutada ainda foi aceita pelo parser.
    pub accepted: u64,
    pub findings: Vec<Finding>,
    pub elapsed: Duration,
}

static HOOK: std::sync::Once = std::sync::Once::new();

fn install_hook() {
    HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            let at = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            if std::env::var_os("SORA_FUZZ_TRACE").is_some() {
                eprintln!(
                    "pânico: {msg} ({at})\n{}",
                    std::backtrace::Backtrace::force_capture()
                );
            }
            LAST_PANIC.with(|l| *l.borrow_mut() = Some(format!("{msg} ({at})")));
        }));
    });
}

/// Roda `iters` iterações de `target`. Pânicos viram [`Finding`]s (um por
/// local de pânico distinto); alocação gigante e travamento abortam o
/// processo com a linha de reprodução.
pub fn run(target: Target, seeds: &Seeds, iters: u64, seed: u64) -> Summary {
    install_hook();
    start_watchdog();
    let start = Instant::now();
    let mut summary = Summary::default();
    let mut seen = std::collections::HashSet::new();
    CTX_TARGET.store(target.index(), Ordering::SeqCst);
    CTX_SEED.store(seed, Ordering::SeqCst);
    let accepted_before = ACCEPTED.with(std::cell::Cell::get);
    for iter in 0..iters {
        CTX_ITER.store(iter, Ordering::SeqCst);
        HEARTBEAT.fetch_add(1, Ordering::Relaxed);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            one(target, seeds, seed, iter)
        }));
        summary.iterations += 1;
        if r.is_err() {
            let message = LAST_PANIC
                .with(|l| l.borrow_mut().take())
                .unwrap_or_default();
            // Agrupa pelo local do pânico (o que vem entre parênteses).
            let key = message.rsplit('(').next().unwrap_or("").to_string();
            if seen.insert(key) {
                summary.findings.push(Finding {
                    target: target.name(),
                    seed,
                    iter,
                    message,
                });
            }
        }
    }
    CTX_TARGET.store(u64::MAX, Ordering::SeqCst);
    summary.accepted = ACCEPTED.with(std::cell::Cell::get) - accepted_before;
    summary.elapsed = start.elapsed();
    summary
}

#[cfg(test)]
mod tests;
