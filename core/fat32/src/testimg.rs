//! Disco de conformance da A3b (resgate FAT32), igual nas duas edições.
//!
//! 40 MiB: `SORARESC` no início do setor 0 (área de boot da MBR), MBR com uma
//! partição FAT32 (tipo 0x0C) do LBA 2048 ao fim, rótulo `SORARESC`, e:
//!
//! ```text
//! /leiame.txt        "disco de teste do SORAOS\n"   nome longo "Leia-me primeiro.txt"
//! /docs/             pasta                          nome longo "Documentos Importantes"
//! /docs/nota.txt     "ola do disco\n"
//! /docs/grande.bin   70000 bytes (byte i = i % 251) — vários clusters
//! /vazio/            pasta vazia
//! ```

use alloc::vec;
use alloc::vec::Vec;

use crate::{BlockDevice, Fat32, IoError, SECTOR};

pub const MAGIC: &[u8; 8] = b"SORARESC";
pub const SECTORS: u64 = 81_920;
pub const PART_START: u64 = 2048;
pub const LABEL: &str = "SORARESC";
pub const BIG_LEN: usize = 70_000;

/// Conteúdo de `/docs/grande.bin`.
pub fn big_file() -> Vec<u8> {
    (0..BIG_LEN).map(|i| (i % 251) as u8).collect()
}

struct Slice<'a>(&'a mut [u8]);

impl BlockDevice for Slice<'_> {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let at = lba as usize * SECTOR;
        buf.copy_from_slice(self.0.get(at..at + buf.len()).ok_or(IoError)?);
        Ok(())
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), IoError> {
        let at = lba as usize * SECTOR;
        self.0
            .get_mut(at..at + buf.len())
            .ok_or(IoError)?
            .copy_from_slice(buf);
        Ok(())
    }
    fn sectors(&self) -> u64 {
        (self.0.len() / SECTOR) as u64
    }
}

pub fn rescue_image() -> Vec<u8> {
    let mut img = vec![0u8; SECTORS as usize * SECTOR];
    img[..8].copy_from_slice(MAGIC);
    let e = &mut img[446..462];
    e[4] = 0x0C;
    e[8..12].copy_from_slice(&(PART_START as u32).to_le_bytes());
    e[12..16].copy_from_slice(&((SECTORS - PART_START) as u32).to_le_bytes());
    img[510] = 0x55;
    img[511] = 0xAA;

    let part = &mut img[PART_START as usize * SECTOR..];
    crate::format(&mut Slice(part), LABEL, 0x5052_4553).expect("formatar FAT32 de teste");
    let mut fs = Fat32::mount(Slice(part)).expect("montar FAT32 de teste");
    fs.write_file("/leiame.txt", b"disco de teste do SORAOS\n")
        .unwrap();
    fs.mkdir("/docs").unwrap();
    fs.write_file("/docs/nota.txt", b"ola do disco\n").unwrap();
    fs.write_file("/docs/grande.bin", &big_file()).unwrap();
    fs.mkdir("/vazio").unwrap();
    fs.set_long_name("/leiame.txt", "Leia-me primeiro.txt")
        .unwrap();
    fs.set_long_name("/docs", "Documentos Importantes").unwrap();
    drop(fs);
    img
}
