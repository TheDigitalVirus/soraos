//! Formatação FAT32 (layout padrão da especificação da Microsoft).

use alloc::vec;

use crate::{BlockDevice, Error, Result, SECTOR};

const RESERVED: u32 = 32;
const NUM_FATS: u32 = 2;
const MIN_CLUSTERS: u64 = 65_525;

/// Setores por cluster recomendados para o tamanho do volume.
fn sectors_per_cluster(total: u64) -> u32 {
    match total {
        t if t < 532_480 => 1,     // < 260 MiB
        t if t < 16_777_216 => 8,  // < 8 GiB
        t if t < 33_554_432 => 16, // < 16 GiB
        _ => 32,
    }
}

/// Formata o dispositivo inteiro como FAT32 com o rótulo dado (até 11 bytes ASCII).
pub fn format<D: BlockDevice>(dev: &mut D, label: &str, volume_id: u32) -> Result<()> {
    let total = dev.sectors();
    if total > u32::MAX as u64 {
        return Err(Error::Unsupported("volume grande demais para FAT32"));
    }
    let spc = sectors_per_cluster(total);
    // Fórmula da especificação para o tamanho da FAT.
    let tmp1 = total - RESERVED as u64;
    let tmp2 = (256 * spc as u64 + NUM_FATS as u64) / 2;
    let fat_size = tmp1.div_ceil(tmp2);
    let data_start = RESERVED as u64 + NUM_FATS as u64 * fat_size;
    let clusters = (total.saturating_sub(data_start)) / spc as u64;
    if clusters < MIN_CLUSTERS {
        return Err(Error::Unsupported(
            "volume pequeno demais para FAT32 (mín. ~33 MiB)",
        ));
    }

    let mut label_bytes = [b' '; 11];
    for (d, s) in label_bytes.iter_mut().zip(label.bytes()) {
        *d = s.to_ascii_uppercase();
    }

    // Setor de boot.
    let mut bs = [0u8; SECTOR];
    bs[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    bs[3..11].copy_from_slice(b"SORAOS  ");
    bs[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    bs[13] = spc as u8;
    bs[14..16].copy_from_slice(&(RESERVED as u16).to_le_bytes());
    bs[16] = NUM_FATS as u8;
    bs[21] = 0xF8; // mídia fixa
    bs[24..26].copy_from_slice(&32u16.to_le_bytes()); // setores por trilha
    bs[26..28].copy_from_slice(&64u16.to_le_bytes()); // cabeças
    bs[32..36].copy_from_slice(&(total as u32).to_le_bytes());
    bs[36..40].copy_from_slice(&(fat_size as u32).to_le_bytes());
    bs[44..48].copy_from_slice(&2u32.to_le_bytes()); // cluster da raiz
    bs[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo
    bs[50..52].copy_from_slice(&6u16.to_le_bytes()); // cópia do boot
    bs[64] = 0x80;
    bs[66] = 0x29;
    bs[67..71].copy_from_slice(&volume_id.to_le_bytes());
    bs[71..82].copy_from_slice(&label_bytes);
    bs[82..90].copy_from_slice(b"FAT32   ");
    bs[510] = 0x55;
    bs[511] = 0xAA;

    // FSInfo: contagens "desconhecidas" (0xFFFFFFFF) — sempre válido.
    let mut fsinfo = [0u8; SECTOR];
    fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    fsinfo[488..492].copy_from_slice(&u32::MAX.to_le_bytes());
    fsinfo[492..496].copy_from_slice(&u32::MAX.to_le_bytes());
    fsinfo[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());

    // Zera área reservada, FATs e o cluster da raiz.
    let zero = [0u8; SECTOR];
    let clear_until = data_start + spc as u64;
    for lba in 0..clear_until {
        dev.write(lba, &zero)?;
    }
    dev.write(0, &bs)?;
    dev.write(1, &fsinfo)?;
    dev.write(6, &bs)?;
    dev.write(7, &fsinfo)?;

    // FAT[0], FAT[1] reservados; FAT[2] = fim de cadeia (raiz).
    let mut fat0 = vec![0u8; SECTOR];
    fat0[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
    fat0[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    fat0[8..12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    for copy in 0..NUM_FATS as u64 {
        dev.write(RESERVED as u64 + copy * fat_size, &fat0)?;
    }
    Ok(())
}
