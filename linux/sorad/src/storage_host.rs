//! `sora:app/storage` (A3a) na Linux Edition: imagens de disco passadas com
//! `--disk`, abertas **somente para leitura**.

use std::io::{Read, Seek, SeekFrom};

use sora_host_common::Capability;
use sora_host_common::storage::{SECTOR, check_read, no_disk};

use crate::AppState;
use crate::sora::app::storage::{self, DiskInfo};

impl storage::Host for AppState {
    fn disks(&mut self) -> wasmtime::Result<Vec<DiskInfo>> {
        self.require(Capability::Storage, "sora:app/storage")?;
        Ok(self
            .ctx
            .disks
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let len = std::fs::metadata(p).ok()?.len();
                Some(DiskInfo {
                    id: i as u32,
                    name: p.file_stem()?.to_string_lossy().into_owned(),
                    sectors: len / SECTOR,
                    read_only: true,
                })
            })
            .collect())
    }

    fn read(
        &mut self,
        disk: u32,
        lba: u64,
        count: u32,
    ) -> wasmtime::Result<Result<Vec<u8>, String>> {
        self.require(Capability::Storage, "sora:app/storage")?;
        let Some(path) = self.ctx.disks.get(disk as usize) else {
            return Ok(Err(no_disk(disk)));
        };
        let r = (|| {
            let mut f = std::fs::File::open(path).map_err(|e| format!("erro de leitura: {e}"))?;
            let sectors = f
                .metadata()
                .map_err(|e| format!("erro de leitura: {e}"))?
                .len()
                / SECTOR;
            check_read(sectors, lba, count)?;
            f.seek(SeekFrom::Start(lba * SECTOR))
                .map_err(|e| format!("erro de leitura: {e}"))?;
            let mut buf = vec![0u8; count as usize * SECTOR as usize];
            f.read_exact(&mut buf)
                .map_err(|e| format!("erro de leitura: {e}"))?;
            Ok(buf)
        })();
        Ok(r)
    }
}
