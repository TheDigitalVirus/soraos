//! `sysimg`: imagem de sistema **somente leitura**, assinada (ed25519) e
//! verificada por hash, com boot A/B e rollback (C9).
//!
//! Formato v2 e bloco de controle: `libs/sysimg` (`sora-sysimg`, spec em
//! `docs/storage.md`). A assinatura do cabeçalho é conferida com a chave
//! embutida no kernel (`assets/keys`, ver `build.rs`); o índice, pelo hash do
//! cabeçalho; cada arquivo, a cada leitura.
//!
//! Origem, nesta ordem:
//! 1. o **disco do sistema A/B** (virtio, setor 0 = `SORABOOT`): escolhe o slot
//!    pelo bloco de controle, gasta uma tentativa se o slot ainda não foi
//!    confirmado e, se a imagem não verificar, marca o slot e tenta o outro;
//! 2. o **ramdisk** do bootloader (PC de verdade, C11a): a mesma imagem
//!    assinada, sem A/B (o pendrive de boot é só leitura);
//! 3. o **disco instalado** (I5e): sem ramdisk, qualquer disco (virtio, SATA, NVMe) com uma GPT
//!    que tenha a partição `SORABOOT` com o bloco de controle; os slots (setores absolutos do
//!    disco, tipicamente as partições `SORA-SLOT-A/B`) funcionam como no item 1. Com ramdisk o
//!    kernel subiu de uma mídia removível e **ignora** o disco instalado.
//!
//! Atualização ([`install`]): uma imagem nova, conferida inteira (assinatura,
//! índice, todos os arquivos, `generation` maior que a atual e que a de um slot pendente), é gravada no
//! slot que não está em uso, relida e conferida de novo, e o bloco de
//! controle passa a apontar para ela (três tentativas). O kernel só grava no
//! disco que tem o bloco de controle, e só no slot inativo e no setor 0.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_sysimg::boot::{self, Control};
use sora_sysimg::{Header, SECTOR as SECTOR_LEN};

use crate::drivers::block::{self, Bus};
use crate::drivers::virtio::{self, SECTOR};
use crate::sync::IrqMutex;

include!(concat!(env!("OUT_DIR"), "/sysimg_key.rs"));

pub use sora_sysimg::Entry;
pub use sora_sysimg::MAGIC;

/// De onde vêm os bytes da imagem.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Disco `disk` (índice da camada de blocos), a partir do byte `base` (um slot).
    Disk { disk: usize, base: u64 },
    /// Ramdisk do bootloader.
    Ram(&'static [u8]),
}

struct Mounted {
    src: Source,
    header: Header,
    entries: Vec<Entry>,
}

/// Como o sistema subiu (para o diagnóstico e para confirmar o boot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    /// Slot `slot` do disco A/B `disk`.
    Slot {
        disk: usize,
        /// Setor do disco onde está o bloco de controle (0 no disco A/B dos gates).
        control: u64,
        slot: usize,
        /// O slot preferido falhou e este é o outro (rollback).
        fell_back: bool,
        /// Tentativas que sobraram, se o slot ainda não foi confirmado.
        tries: Option<u8>,
    },
    Ram,
}

static RAMDISK: IrqMutex<Option<&'static [u8]>> = IrqMutex::new(None);
static SYSIMG: IrqMutex<Option<Mounted>> = IrqMutex::new(None);
static BOOT: IrqMutex<Option<Boot>> = IrqMutex::new(None);

/// Registra o ramdisk do bootloader (endereço virtual já mapeado).
///
/// # Safety
/// `addr..addr + len` tem de ser memória mapeada que nunca é liberada nem
/// escrita (o bootloader a reserva como `Bootloader` no mapa de memória).
pub unsafe fn set_ramdisk(addr: u64, len: u64) {
    if len == 0 {
        return;
    }
    // SAFETY: contrato desta função.
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len as usize) };
    *RAMDISK.lock() = Some(bytes);
}

/// O ramdisk, se o bootloader carregou um.
pub fn ramdisk() -> Option<&'static [u8]> {
    *RAMDISK.lock()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotMounted,
    NotFound,
    Io,
    Corrupt(&'static str),
    HashMismatch,
    /// Assinatura, chave ou cabeçalho inválidos.
    Verify(sora_sysimg::Error),
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Error::NotMounted => "sysimg não montada",
            Error::NotFound => "sysimg não encontrada",
            Error::Io => "erro de E/S",
            Error::Corrupt(m) => m,
            Error::HashMismatch => "hash não confere",
            Error::Verify(e) => e.message(),
        }
    }
}

impl From<sora_sysimg::Error> for Error {
    fn from(e: sora_sysimg::Error) -> Self {
        match e {
            sora_sysimg::Error::NotImage => Error::NotFound,
            sora_sysimg::Error::FileHash | sora_sysimg::Error::IndexHash => Error::HashMismatch,
            other => Error::Verify(other),
        }
    }
}

/// Lê `len` bytes a partir de `offset` (bytes) da origem.
fn read_at(src: Source, offset: u64, len: u64) -> Result<Vec<u8>, Error> {
    match src {
        Source::Disk { disk, base } => read_disk(
            disk,
            base.checked_add(offset)
                .ok_or(Error::Corrupt("deslocamento inválido"))?,
            len,
        ),
        Source::Ram(bytes) => {
            let end = offset
                .checked_add(len)
                .ok_or(Error::Corrupt("deslocamento inválido"))?;
            bytes
                .get(offset as usize..end as usize)
                .map(<[u8]>::to_vec)
                .ok_or(Error::Corrupt("leitura além do fim do ramdisk"))
        }
    }
}

fn read_disk(disk: usize, offset: u64, len: u64) -> Result<Vec<u8>, Error> {
    let first = offset / SECTOR as u64;
    let last = (offset + len.max(1) - 1) / SECTOR as u64;
    let sectors = (last - first + 1) as usize;
    if last >= block::sectors(disk).ok_or(Error::Io)? {
        return Err(Error::Corrupt("leitura além do fim do disco"));
    }
    let mut buf = vec![0u8; sectors * SECTOR];
    // Em pedaços (limita os bounce buffers do virtio).
    for (i, chunk) in buf.chunks_mut(64 * SECTOR).enumerate() {
        block::read(disk, first + (i * 64) as u64, chunk).map_err(|_| Error::Io)?;
    }
    let start = (offset - first * SECTOR as u64) as usize;
    Ok(buf[start..start + len as usize].to_vec())
}

/// Abre e verifica (assinatura + hash do índice) a imagem de `src`.
/// `Err(NotFound)` se não houver imagem ali.
fn open(src: Source) -> Result<Mounted, Error> {
    let sector = read_at(src, 0, SECTOR_LEN as u64).map_err(|_| Error::NotFound)?;
    let header = sora_sysimg::verify_header(&sector, SYSIMG_KEYS)?;
    let index = read_at(src, header.index_off, header.index_len)?;
    let entries = sora_sysimg::verify_index(&header, &index)?;
    Ok(Mounted {
        src,
        header,
        entries,
    })
}

impl Mounted {
    fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        let e = self
            .entries
            .iter()
            .find(|e| e.path == path)
            .ok_or(Error::NotFound)?;
        let data = read_at(self.src, e.offset, e.len)?;
        sora_sysimg::verify_file(e, &data)?;
        Ok(data)
    }

    /// Lê e confere todos os arquivos.
    fn verify_all(&self) -> Result<usize, Error> {
        for e in &self.entries {
            self.read(&e.path)?;
        }
        Ok(self.entries.len())
    }
}

// --- disco A/B ------------------------------------------------------------------

/// Onde está o bloco de controle de boot: o disco (índice da camada de blocos) e o setor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub disk: usize,
    pub control: u64,
}

/// Disco virtio com o bloco de controle de boot no setor 0 (o disco A/B dos gates).
fn legacy_volume() -> Option<Volume> {
    (0..virtio::disk_count())
        .find(|&d| {
            let mut s = [0u8; SECTOR];
            virtio::read_sectors(d, 0, &mut s).is_ok() && &s[..8] == boot::MAGIC
        })
        .map(|disk| Volume { disk, control: 0 })
}

/// Procura, na GPT do disco `disk`, a partição `SORABOOT` com um bloco de controle (I5e).
/// Pendrives USB não valem (o de boot é um).
pub fn locate_gpt_volume(disk: usize) -> Option<Volume> {
    use sora_parts::layout::{self, Role};
    use sora_parts::{Table, read_table};

    if matches!(block::locate(disk)?, Bus::Usb(_)) {
        return None;
    }
    let sectors = block::sectors(disk)?;
    let table = read_table(sectors, |lba, n| {
        let mut buf = vec![0u8; n as usize * SECTOR];
        for (i, c) in buf.chunks_mut(64 * SECTOR).enumerate() {
            block::read(disk, lba + (i * 64) as u64, c).map_err(|()| String::from("erro de leitura"))?;
        }
        Ok(buf)
    })
    .ok()?;
    let Table::Gpt { partitions, .. } = table else {
        return None;
    };
    let p = layout::find_role(&partitions, Role::Control)?;
    let mut s = [0u8; SECTOR];
    block::read(disk, p.first_lba, &mut s).ok()?;
    (&s[..8] == boot::MAGIC).then_some(Volume { disk, control: p.first_lba })
}

/// O volume A/B: o disco dos gates e, sem ramdisk, o disco instalado (ver o topo do arquivo).
pub fn ab_volume() -> Option<Volume> {
    legacy_volume().or_else(|| {
        if ramdisk().is_some() {
            return None;
        }
        (0..block::count()).find_map(locate_gpt_volume)
    })
}

/// Disco do volume A/B.
pub fn ab_disk() -> Option<usize> {
    ab_volume().map(|v| v.disk)
}

pub fn read_control(v: Volume) -> Result<Control, Error> {
    let mut s = [0u8; SECTOR];
    block::read(v.disk, v.control, &mut s).map_err(|_| Error::Io)?;
    let c = Control::parse(&s)
        .map_err(Error::Corrupt)?
        .ok_or(Error::NotFound)?;
    let total = block::sectors(v.disk).ok_or(Error::Io)?;
    if c.slots.iter().any(|s| s.offset + s.size > total) {
        return Err(Error::Corrupt("slot além do fim do disco"));
    }
    Ok(c)
}

/// Grava o bloco de controle (a única escrita fora de um slot).
fn write_control(v: Volume, c: &Control) -> Result<(), Error> {
    if ab_volume() != Some(v) {
        return Err(Error::Corrupt("disco sem bloco de controle"));
    }
    block::write(v.disk, v.control, &c.encode()).map_err(|_| Error::Io)
}

/// Bloco de controle atual do disco A/B (diagnóstico e gates).
pub fn control() -> Option<Control> {
    read_control(ab_volume()?).ok()
}

fn slot_source(disk: usize, c: &Control, slot: usize) -> Source {
    Source::Disk {
        disk,
        base: c.slots[slot].offset * SECTOR as u64,
    }
}

/// Escolhe o slot e monta (ver o topo do arquivo).
fn mount_ab(v: Volume) -> Result<(Mounted, Boot), Error> {
    let disk = v.disk;
    let mut c = read_control(v)?;
    let preferred = c.choose();
    let mut last = Error::Corrupt("nenhum slot pode dar boot");
    while let Some(slot) = c.choose() {
        c.begin_attempt(slot);
        write_control(v, &c)?;
        match open(slot_source(disk, &c, slot)) {
            Ok(m) => {
                let s = c.slots[slot];
                // Rollback: o slot preferido falhou agora, ou o outro tem
                // prioridade maior e não pôde ser usado (tentativas esgotadas).
                let skipped = c.slots[1 - slot].priority > s.priority;
                let boot = Boot::Slot {
                    disk,
                    control: v.control,
                    slot,
                    fell_back: preferred != Some(slot) || skipped,
                    tries: (!s.successful).then_some(s.tries),
                };
                return Ok((m, boot));
            }
            Err(e) => {
                crate::kprintln!(
                    "sysimg: slot {} não verifica ({}): marcado como inutilizável",
                    boot::name(slot),
                    e.message()
                );
                c.mark_unbootable(slot);
                write_control(v, &c)?;
                last = e;
            }
        }
    }
    Err(last)
}

/// Procura a `sysimg` (disco A/B, depois o ramdisk), verifica e monta.
/// Retorna o número de arquivos e se veio do ramdisk.
pub fn mount() -> Result<(usize, bool), Error> {
    let (m, boot) = match ab_volume() {
        Some(v) => mount_ab(v)?,
        None => (
            open(Source::Ram(ramdisk().ok_or(Error::NotFound)?))?,
            Boot::Ram,
        ),
    };
    let n = m.entries.len();
    *SYSIMG.lock() = Some(m);
    *BOOT.lock() = Some(boot);
    Ok((n, boot == Boot::Ram))
}

/// Como o sistema subiu.
pub fn boot_state() -> Option<Boot> {
    *BOOT.lock()
}

/// Cabeçalho da imagem montada.
pub fn header() -> Option<Header> {
    SYSIMG.lock().as_ref().map(|m| m.header)
}

/// O sistema subiu inteiro: confirma o slot (para de gastar tentativas).
/// Sem efeito no ramdisk ou se já confirmado.
pub fn mark_successful() -> Result<(), Error> {
    let Some(Boot::Slot { disk, control, slot, .. }) = boot_state() else {
        return Ok(());
    };
    let v = Volume { disk, control };
    let mut c = read_control(v)?;
    if c.slots[slot].successful {
        return Ok(());
    }
    c.mark_successful(slot);
    write_control(v, &c)?;
    if let Some(Boot::Slot { tries, .. }) = BOOT.lock().as_mut() {
        *tries = None;
    }
    Ok(())
}

/// Resultado de uma instalação.
#[derive(Debug, Clone, Copy)]
pub struct Installed {
    pub slot: usize,
    pub generation: u64,
    pub files: usize,
}

/// Instala `img` no slot que não está em uso (ver o topo do arquivo).
pub fn install(img: &[u8]) -> Result<Installed, Error> {
    let Some(Boot::Slot { disk, control, slot, .. }) = boot_state() else {
        return Err(Error::Corrupt("o sistema não subiu de um disco A/B"));
    };
    let v = Volume { disk, control };
    let current = header().ok_or(Error::NotMounted)?.generation;
    let (h, _) = sora_sysimg::verify_image(img, SYSIMG_KEYS)?;
    if h.generation <= current {
        return Err(Error::Corrupt(
            "a atualização não é mais nova que o sistema atual",
        ));
    }
    let mut c = read_control(v)?;
    if h.generation <= c.newest_usable() {
        return Err(Error::Corrupt(
            "essa geração (ou uma mais nova) já está instalada à espera de boot",
        ));
    }
    let target = 1 - slot;
    let s = c.slots[target];
    let len = h.image_len as usize;
    if (len as u64).div_ceil(SECTOR as u64) > s.size {
        return Err(Error::Corrupt("a atualização não cabe no slot"));
    }
    // O slot alvo deixa de ser escolhível antes de mudar (queda no meio =
    // continua no slot atual).
    c.mark_unbootable(target);
    write_control(v, &c)?;
    for (i, chunk) in img[..len].chunks(64 * SECTOR).enumerate() {
        let mut buf = chunk.to_vec();
        buf.resize(chunk.len().div_ceil(SECTOR) * SECTOR, 0);
        block::write(disk, s.offset + (i * 64) as u64, &buf).map_err(|_| Error::Io)?;
    }
    // Relê do disco e confere tudo de novo.
    let written = open(slot_source(disk, &c, target))?;
    if written.header != h {
        return Err(Error::Corrupt("o slot gravado não confere"));
    }
    let files = written.verify_all()?;
    c.stage(target, h.generation);
    write_control(v, &c)?;
    Ok(Installed {
        slot: target,
        generation: h.generation,
        files,
    })
}

/// Atualização à espera num disco virtio (uma sysimg solta, setor 0 =
/// `SORAIMG2`, que não é o disco A/B): lida inteira, sem conferir ainda.
pub fn staged_update() -> Option<Vec<u8>> {
    let ab = ab_disk();
    (0..virtio::disk_count())
        .filter(|&d| Some(d) != ab)
        .find_map(|d| {
            let src = Source::Disk { disk: d, base: 0 };
            let sector = read_at(src, 0, SECTOR_LEN as u64).ok()?;
            let h = Header::parse(&sector).ok()?;
            read_at(src, 0, h.image_len).ok()
        })
}

/// Confere o ramdisk contra a imagem montada (gate `FS sysimg ramdisk`):
/// mesma lista de arquivos e cada arquivo lido com hash correto e idêntico.
/// Retorna quantos arquivos foram comparados.
pub fn verify_ramdisk() -> Result<usize, Error> {
    let ram = open(Source::Ram(ramdisk().ok_or(Error::NotFound)?))?;
    let paths: Vec<String> = list().into_iter().map(|e| e.path).collect();
    let ram_paths: Vec<String> = ram.entries.iter().map(|e| e.path.clone()).collect();
    if paths != ram_paths {
        return Err(Error::Corrupt("ramdisk com outra lista de arquivos"));
    }
    for p in &paths {
        if ram.read(p)? != read(p)? {
            return Err(Error::Corrupt("arquivo diferente no ramdisk"));
        }
    }
    Ok(paths.len())
}

/// Lê um arquivo inteiro, verificando o SHA-256.
pub fn read(path: &str) -> Result<Vec<u8>, Error> {
    let (src, entry) = {
        let guard = SYSIMG.lock();
        let m = guard.as_ref().ok_or(Error::NotMounted)?;
        let e = m
            .entries
            .iter()
            .find(|e| e.path == path)
            .ok_or(Error::NotFound)?;
        (m.src, e.clone())
    };
    let data = read_at(src, entry.offset, entry.len)?;
    sora_sysimg::verify_file(&entry, &data)?;
    Ok(data)
}

/// Lista os caminhos da imagem.
pub fn list() -> Vec<Entry> {
    SYSIMG
        .lock()
        .as_ref()
        .map(|m| m.entries.clone())
        .unwrap_or_default()
}
