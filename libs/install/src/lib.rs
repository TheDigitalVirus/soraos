//! Instalador do SORAOS Core (I5f, ADR-039): grava o layout GPT, a ESP, o slot A, o `/data` e o
//! bloco de controle num disco. `no_std` + `alloc`; o disco entra pelo trait [`Target`], então o
//! mesmo código roda no app `installer` (por `storage.write`) e nos testes de host (memória).
//!
//! A ordem das fases é parte do contrato: **o bloco de controle é o último a ser gravado**. Uma
//! instalação interrompida deixa um disco com GPT e sem controle, que o kernel não reconhece como
//! sistema (`SYSIMG gpt`), em vez de um sistema pela metade.
//!
//! 1. [`plan_layout`] e [`write_gpt`]: tabela GPT (MBR protetora, primária e reserva);
//! 2. [`write_esp`]: FAT32 com `EFI/BOOT/BOOTX64.EFI`, `kernel-x86_64` e `boot.json`;
//! 3. [`SlotWriter`]: a imagem do sistema no slot A, em pedaços (cabe em qualquer memória);
//! 4. [`write_data`]: vibe-fs em `SORA-DATA` com `/settings.cfg`;
//! 5. [`write_control`]: o bloco de controle (slot A confirmado, slot B vazio);
//! 6. [`verify`]: relê tudo do disco.

#![no_std]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use sha2::{Digest, Sha256};
use sora_fat32::{BlockDevice as FatDevice, Fat32, IoError};
use sora_host_common::settings::Prefs;
pub use sora_parts::Guid;
use sora_parts::layout::{self, Layout, PlanError, Role};
use sora_parts::{SECTOR, Table, gpt_blocks, read_table};
use sora_sysimg::Header;
use sora_sysimg::boot::Control;

/// Arquivos da ESP, na ordem em que o firmware os usa.
pub struct Files<'a> {
    /// `EFI/BOOT/BOOTX64.EFI`: o bootloader.
    pub boot_efi: &'a [u8],
    /// `kernel-x86_64`.
    pub kernel: &'a [u8],
    /// `boot.json`: configuração do bootloader.
    pub boot_json: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// O disco é pequeno demais (ou a imagem é vazia).
    Plan(PlanError),
    /// Falha de leitura ou escrita no disco.
    Io,
    /// Erro do FAT32 da ESP.
    Fat(sora_fat32::Error),
    /// Erro do vibe-fs do `/data`.
    Data(String),
    /// A imagem do sistema não é válida ou não cabe no slot.
    Image(&'static str),
    /// A verificação final achou algo diferente do esperado.
    Verify(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Plan(e) => write!(f, "{e}"),
            Error::Io => write!(f, "erro de leitura ou escrita no disco"),
            Error::Fat(e) => write!(f, "ESP: {e:?}"),
            Error::Data(e) => write!(f, "/data: {e}"),
            Error::Image(e) => write!(f, "imagem do sistema: {e}"),
            Error::Verify(e) => write!(f, "verificação: {e}"),
        }
    }
}

impl From<PlanError> for Error {
    fn from(e: PlanError) -> Self {
        Error::Plan(e)
    }
}

impl From<sora_fat32::Error> for Error {
    fn from(e: sora_fat32::Error) -> Self {
        Error::Fat(e)
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// O disco de destino, em setores de 512 bytes.
pub trait Target {
    fn sectors(&self) -> u64;
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()>;
    /// Grava setores inteiros e só volta com o dado durável.
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<()>;
}

/// Planeja o disco para uma imagem de `image_len` bytes (ver `sora_parts::layout::plan`).
pub fn plan_layout<T: Target>(t: &T, image_len: u64) -> Result<Layout> {
    Ok(layout::plan(t.sectors(), image_len)?)
}

fn part(layout: &Layout, role: Role) -> Result<layout::Planned> {
    layout
        .get(role)
        .copied()
        .ok_or(Error::Image("layout sem a partição"))
}

/// Grava a MBR protetora e as GPT primária e reserva. `disk_guid` identifica o disco.
pub fn write_gpt<T: Target>(t: &mut T, layout: &Layout, disk_guid: Guid) -> Result<()> {
    let g = gpt_blocks(t.sectors(), disk_guid, &layout.gpt_parts());
    t.write(0, &g.mbr)?;
    t.write(1, &g.primary)?;
    t.write(g.backup_lba, &g.backup)
}

/// Uma partição como dispositivo do FAT32.
struct FatPart<'a, T> {
    t: &'a mut T,
    first: u64,
    sectors: u64,
}

impl<T: Target> FatDevice for FatPart<'_, T> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError> {
        if lba + (buf.len() / SECTOR) as u64 > self.sectors {
            return Err(IoError);
        }
        self.t.read(self.first + lba, buf).map_err(|_| IoError)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), IoError> {
        if lba + (buf.len() / SECTOR) as u64 > self.sectors {
            return Err(IoError);
        }
        self.t.write(self.first + lba, buf).map_err(|_| IoError)
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }
}

/// Rótulo e número de série do volume da ESP.
pub const ESP_LABEL: &str = "SORA-ESP";
const ESP_VOLUME_ID: u32 = 0x534F_5241;

/// Formata a ESP e grava os arquivos de boot.
pub fn write_esp<T: Target>(t: &mut T, layout: &Layout, files: &Files<'_>) -> Result<()> {
    let p = part(layout, Role::Esp)?;
    let mut dev = FatPart {
        t,
        first: p.first_lba,
        sectors: p.sectors(),
    };
    sora_fat32::format(&mut dev, ESP_LABEL, ESP_VOLUME_ID)?;
    let mut fs = Fat32::mount(dev)?;
    fs.mkdir("/EFI")?;
    fs.mkdir("/EFI/BOOT")?;
    fs.write_file("/EFI/BOOT/BOOTX64.EFI", files.boot_efi)?;
    fs.write_file_long("/kernel-x86_64", files.kernel)?;
    fs.write_file_long("/boot.json", files.boot_json)?;
    Ok(())
}

/// Grava a imagem do sistema no slot A em pedaços, na ordem. O último pedaço parcial fica
/// guardado até completar um setor; [`SlotWriter::finish`] o descarrega.
pub struct SlotWriter {
    first: u64,
    capacity: u64,
    written: u64,
    tail: Vec<u8>,
    /// SHA-256 de tudo que chegou (a imagem inteira, sem o preenchimento do último setor).
    hasher: Sha256,
    /// Os primeiros 512 bytes, para ler o cabeçalho (geração) sem reler o disco.
    head: Vec<u8>,
}

/// O que sobra de uma imagem gravada: tamanho, SHA-256 e o cabeçalho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub len: u64,
    pub sha256: [u8; 32],
    /// `None` se a imagem tem menos de um setor ou o cabeçalho não confere.
    pub header: Option<Header>,
}

/// Quantos setores vão por escrita (256 = o máximo de `storage.write`).
const CHUNK_SECTORS: usize = 256;

impl SlotWriter {
    pub fn new(layout: &Layout) -> Result<SlotWriter> {
        let p = part(layout, Role::SlotA)?;
        Ok(SlotWriter {
            first: p.first_lba,
            capacity: p.sectors() * SECTOR as u64,
            written: 0,
            tail: Vec::new(),
            hasher: Sha256::new(),
            head: Vec::new(),
        })
    }

    /// Bytes recebidos até agora.
    pub fn len(&self) -> u64 {
        self.written + self.tail.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn write<T: Target>(&mut self, t: &mut T, data: &[u8]) -> Result<()> {
        if self.len() + data.len() as u64 > self.capacity {
            return Err(Error::Image("a imagem não cabe no slot"));
        }
        self.hasher.update(data);
        if self.head.len() < SECTOR {
            let n = (SECTOR - self.head.len()).min(data.len());
            self.head.extend_from_slice(&data[..n]);
        }
        self.tail.extend_from_slice(data);
        let whole = self.tail.len() / SECTOR * SECTOR;
        let step = CHUNK_SECTORS * SECTOR;
        let mut at = 0;
        while at < whole {
            let n = (whole - at).min(step);
            t.write(
                self.first + self.written / SECTOR as u64,
                &self.tail[at..at + n],
            )?;
            self.written += n as u64;
            at += n;
        }
        self.tail.drain(..whole);
        Ok(())
    }

    /// Descarrega o resto (completado com zeros até o setor) e devolve o tamanho total.
    pub fn finish<T: Target>(self, t: &mut T) -> Result<u64> {
        Ok(self.finish_full(t)?.len)
    }

    /// Como [`SlotWriter::finish`], devolvendo também o SHA-256 e o cabeçalho da imagem.
    pub fn finish_full<T: Target>(mut self, t: &mut T) -> Result<Written> {
        let len = self.len();
        if !self.tail.is_empty() {
            self.tail.resize(SECTOR, 0);
            t.write(self.first + self.written / SECTOR as u64, &self.tail)?;
        }
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&self.hasher.finalize());
        let header = if self.head.len() == SECTOR {
            Header::parse(&self.head).ok()
        } else {
            None
        };
        Ok(Written {
            len,
            sha256,
            header,
        })
    }
}

/// Grava a imagem inteira (para quem já a tem na memória).
pub fn write_image<T: Target>(t: &mut T, layout: &Layout, image: &[u8]) -> Result<u64> {
    let mut w = SlotWriter::new(layout)?;
    w.write(t, image)?;
    w.finish(t)
}

/// Relê o slot A e confere que os `len` bytes gravados têm o SHA-256 esperado (pega erro de
/// gravação que o `write` não acusou).
pub fn verify_slot<T: Target>(
    t: &mut T,
    layout: &Layout,
    len: u64,
    sha256: &[u8; 32],
) -> Result<()> {
    let a = part(layout, Role::SlotA)?;
    if len > a.sectors() * SECTOR as u64 {
        return Err(Error::Image("a imagem não cabe no slot"));
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_SECTORS * SECTOR];
    let (mut done, mut lba) = (0u64, a.first_lba);
    while done < len {
        let n = ((len - done).div_ceil(SECTOR as u64) as usize).min(CHUNK_SECTORS);
        t.read(lba, &mut buf[..n * SECTOR])?;
        let take = ((len - done) as usize).min(n * SECTOR);
        hasher.update(&buf[..take]);
        done += take as u64;
        lba += n as u64;
    }
    if hasher.finalize().as_slice() != sha256 {
        return Err(bad("a imagem gravada no slot A não confere com a baixada"));
    }
    Ok(())
}

/// Uma partição como dispositivo do vibe-fs (que usa `&self`).
struct VibePart<'a, T> {
    t: RefCell<&'a mut T>,
    first: u64,
    sectors: u64,
}

impl<T: Target> vibe_fs::BlockDevice for VibePart<'_, T> {
    fn block_size(&self) -> usize {
        SECTOR
    }
    fn num_blocks(&self) -> u64 {
        self.sectors
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> vibe_fs::Result<()> {
        if lba + (buf.len() / SECTOR) as u64 > self.sectors {
            return Err(vibe_fs::Error::Io);
        }
        self.t
            .borrow_mut()
            .read(self.first + lba, buf)
            .map_err(|_| vibe_fs::Error::Io)
    }
    fn write_blocks(&self, lba: u64, buf: &[u8]) -> vibe_fs::Result<()> {
        if lba + (buf.len() / SECTOR) as u64 > self.sectors {
            return Err(vibe_fs::Error::Io);
        }
        self.t
            .borrow_mut()
            .write(self.first + lba, buf)
            .map_err(|_| vibe_fs::Error::Io)
    }
    fn flush(&self) -> vibe_fs::Result<()> {
        Ok(())
    }
}

/// Arquivo de preferências lido pelo kernel (`/data/settings.cfg`).
pub const SETTINGS_FILE: &str = "/settings.cfg";

fn data_err(e: vibe_fs::Error) -> Error {
    Error::Data(alloc::format!("{e:?}"))
}

/// Formata o `/data` (vibe-fs em `SORA-DATA`) e grava as preferências escolhidas na instalação.
pub fn write_data<T: Target>(t: &mut T, layout: &Layout, prefs: &Prefs, uuid: u64) -> Result<()> {
    let p = part(layout, Role::Data)?;
    let dev = VibePart {
        t: RefCell::new(t),
        first: p.first_lba,
        sectors: p.sectors(),
    };
    vibe_fs::format(
        &dev,
        &vibe_fs::FormatOptions {
            blocks: None,
            uuid,
            time: 0,
        },
    )
    .map_err(data_err)?;
    let mut fs = vibe_fs::Fs::mount(dev, vibe_fs::MountOptions::default()).map_err(data_err)?;
    fs.write_file(SETTINGS_FILE, prefs.to_text().as_bytes())
        .map_err(data_err)?;
    fs.sync().map_err(data_err)
}

/// Grava o bloco de controle: slot A com a imagem confirmada, slot B vazio. **Última fase.**
pub fn write_control<T: Target>(t: &mut T, layout: &Layout, generation: u64) -> Result<()> {
    let (a, b, c) = (
        part(layout, Role::SlotA)?,
        part(layout, Role::SlotB)?,
        part(layout, Role::Control)?,
    );
    let control = Control::with_slots(
        (a.first_lba, a.sectors()),
        (b.first_lba, b.sectors()),
        generation,
    );
    t.write(c.first_lba, &control.encode())
}

/// O que [`verify`] encontrou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub generation: u64,
    pub image_len: u64,
    pub esp_files: usize,
}

fn read_vec<T: Target>(t: &mut T, lba: u64, sectors: u64) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; sectors as usize * SECTOR];
    for (i, c) in buf.chunks_mut(CHUNK_SECTORS * SECTOR).enumerate() {
        t.read(lba + (i * CHUNK_SECTORS) as u64, c)?;
    }
    Ok(buf)
}

fn bad(m: &str) -> Error {
    Error::Verify(m.to_string())
}

/// Relê o disco e confere o que foi instalado: a GPT com os cinco papéis, a ESP com os três
/// arquivos do tamanho certo, o cabeçalho da imagem no slot A e o bloco de controle apontando para
/// ele. Não confere assinatura (isso é do kernel, no boot).
pub fn verify<T: Target>(t: &mut T, expected: &Layout, files: &Files<'_>) -> Result<Report> {
    let sectors = t.sectors();
    let table = read_table(sectors, |lba, n| {
        read_vec(t, lba, n as u64).map_err(|_| "erro de leitura".to_string())
    })
    .map_err(|_| bad("GPT ilegível"))?;
    let Table::Gpt { partitions, .. } = table else {
        return Err(bad("o disco não tem GPT"));
    };
    for p in &expected.parts {
        if layout::find_role(&partitions, p.role) != Some(*p) {
            return Err(Error::Verify(alloc::format!(
                "partição {} diferente do plano",
                p.role.name()
            )));
        }
    }
    // ESP.
    let esp = part(expected, Role::Esp)?;
    let mut fs = Fat32::mount(FatPart {
        t: &mut *t,
        first: esp.first_lba,
        sectors: esp.sectors(),
    })?;
    if fs.label() != ESP_LABEL {
        return Err(bad("rótulo da ESP"));
    }
    for (path, want) in [
        ("/EFI/BOOT/BOOTX64.EFI", files.boot_efi),
        ("/kernel-x86_64", files.kernel),
        ("/boot.json", files.boot_json),
    ] {
        if fs.read_file(path)? != want {
            return Err(Error::Verify(alloc::format!(
                "{path} diferente do esperado"
            )));
        }
    }
    drop(fs);
    // Slot A e controle.
    let a = part(expected, Role::SlotA)?;
    let head = read_vec(t, a.first_lba, 1)?;
    let header = Header::parse(&head).map_err(|_| bad("cabeçalho da imagem no slot A"))?;
    if header.image_len > a.sectors() * SECTOR as u64 {
        return Err(bad("imagem maior que o slot"));
    }
    let c = part(expected, Role::Control)?;
    let ctl = read_vec(t, c.first_lba, 1)?;
    let control = Control::parse(&ctl)
        .map_err(|_| bad("bloco de controle corrompido"))?
        .ok_or_else(|| bad("sem bloco de controle"))?;
    if control.slots[0].offset != a.first_lba
        || control.slots[0].generation != header.generation
        || !control.slots[0].successful
    {
        return Err(bad("o controle não aponta para a imagem do slot A"));
    }
    Ok(Report {
        generation: header.generation,
        image_len: header.image_len,
        esp_files: 3,
    })
}

/// Instala tudo de uma vez, com a imagem na memória. As fases e a ordem são as do topo do arquivo.
pub fn install<T: Target>(
    t: &mut T,
    files: &Files<'_>,
    image: &[u8],
    prefs: &Prefs,
    disk_guid: Guid,
) -> Result<Report> {
    let header = Header::parse(image).map_err(|_| Error::Image("cabeçalho inválido"))?;
    if header.image_len as usize != image.len() {
        return Err(Error::Image("tamanho do cabeçalho diferente do recebido"));
    }
    let layout = plan_layout(t, image.len() as u64)?;
    write_gpt(t, &layout, disk_guid)?;
    write_esp(t, &layout, files)?;
    write_image(t, &layout, image)?;
    write_data(t, &layout, prefs, header.generation ^ 0x534F_5241_4F53)?;
    write_control(t, &layout, header.generation)?;
    verify(t, &layout, files)
}

#[cfg(test)]
mod tests;
