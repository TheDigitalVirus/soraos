//! `disks` — lista os discos e as tabelas de partição (MBR/GPT). Só lê.

use sora_parts::{Table, read_table};
use sora_sdk::storage::{self, SECTOR};
use sora_sdk::{App, println};

struct Disks;

/// Tamanho legível (KiB, MiB, GiB).
fn size(sectors: u64) -> String {
    let bytes = sectors * SECTOR;
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", units[u]) }
}

impl App for Disks {
    fn run() -> Result<(), String> {
        let disks = storage::disks();
        if disks.is_empty() {
            println!("nenhum disco visível");
        }
        for d in disks {
            let reader = |lba: u64, n: u32| storage::read(d.id, lba, n);
            let table = read_table(d.sectors, reader);
            let kind = match &table {
                Ok(Table::None) => "sem tabela de partições".to_string(),
                Ok(Table::Mbr(_)) => "MBR".to_string(),
                Ok(Table::Gpt { disk, .. }) => format!("GPT {disk}"),
                Err(e) => e.to_string(),
            };
            println!(
                "disco {}  {:<8} {:>10} setores ({})  {kind}",
                d.id,
                d.name,
                d.sectors,
                size(d.sectors)
            );
            let parts = match table {
                Ok(Table::Mbr(p)) | Ok(Table::Gpt { partitions: p, .. }) => p,
                _ => continue,
            };
            for p in parts {
                println!(
                    "  #{:<2} {:<22} LBA {:>9}-{:<9} {:>10}  {}",
                    p.index,
                    p.type_name(),
                    p.first_lba,
                    p.last_lba,
                    size(p.sectors()),
                    p.name
                );
            }
        }
        Ok(())
    }
}

sora_sdk::export_app!(Disks);
