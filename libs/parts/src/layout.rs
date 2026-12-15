//! Layout do disco instalado (I5a, ADR-039): quem fica onde, em múltiplos de 1 MiB.
//!
//! ```text
//! GPT: [ESP FAT32 128 MiB][SORABOOT 1 MiB][SORA-SLOT-A][SORA-SLOT-B][SORA-DATA: o resto]
//! ```
//! A ESP leva o bootloader e o kernel (**sem** ramdisk: a sysimg vem dos slots; com ramdisk o
//! kernel assume que subiu de uma mídia removível e ignora o disco instalado); `SORABOOT` leva o
//! bloco de controle do boot A/B, com os slots em setores absolutos do disco; cada slot recebe uma imagem do sistema; `SORA-DATA` é o `/data`
//! (vibe-fs). O kernel acha cada um pelo GUID de tipo e pelo nome.

use alloc::vec::Vec;

use crate::{GPT_FIRST_USABLE, Guid, NewPartition, SECTOR};

/// Tipo GUID do bloco de controle do boot A/B.
pub const SORA_CONTROL: Guid = Guid::parse("59EE4F07-F4AE-4ABC-B180-096B45EC8FA5");
/// Tipo GUID de um slot do sistema (A e B; o nome diz qual).
pub const SORA_SLOT: Guid = Guid::parse("37BC3D8C-EA9F-4C7E-8DA4-FBAC607A3482");
/// Tipo GUID do `/data` (vibe-fs).
pub const SORA_DATA: Guid = Guid::parse("8389E33F-E81F-4DB9-B3E4-F94EFF9F4ABF");

/// Alinhamento das partições: 1 MiB.
pub const ALIGN: u64 = 2048;
/// Tamanho da ESP (128 MiB: o kernel, o bootloader e o ramdisk com folga).
pub const ESP_SECTORS: u64 = 128 * 2048;
/// Bloco de controle.
pub const CONTROL_SECTORS: u64 = 2048;
/// Menor slot (16 MiB) e menor `/data` (64 MiB).
pub const MIN_SLOT_SECTORS: u64 = 16 * 2048;
pub const MIN_DATA_SECTORS: u64 = 64 * 2048;
/// Setores reservados no fim para a GPT reserva.
const BACKUP_SECTORS: u64 = 33;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Esp,
    Control,
    SlotA,
    SlotB,
    Data,
}

impl Role {
    pub const fn name(self) -> &'static str {
        match self {
            Role::Esp => "SORA-ESP",
            Role::Control => "SORABOOT",
            Role::SlotA => "SORA-SLOT-A",
            Role::SlotB => "SORA-SLOT-B",
            Role::Data => "SORA-DATA",
        }
    }

    pub fn kind(self) -> Guid {
        match self {
            Role::Esp => crate::EFI_SYSTEM,
            Role::Control => SORA_CONTROL,
            Role::SlotA | Role::SlotB => SORA_SLOT,
            Role::Data => SORA_DATA,
        }
    }

    pub fn from_name(name: &str) -> Option<Role> {
        [Role::Esp, Role::Control, Role::SlotA, Role::SlotB, Role::Data].into_iter().find(|r| r.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Planned {
    pub role: Role,
    pub first_lba: u64,
    pub last_lba: u64,
}

impl Planned {
    pub fn sectors(&self) -> u64 {
        self.last_lba - self.first_lba + 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub total_sectors: u64,
    pub parts: Vec<Planned>,
}

impl Layout {
    pub fn get(&self, role: Role) -> Option<&Planned> {
        self.parts.iter().find(|p| p.role == role)
    }

    /// As partições no formato de [`crate::gpt_blocks`].
    pub fn gpt_parts(&self) -> Vec<NewPartition<'static>> {
        self.parts
            .iter()
            .map(|p| NewPartition { kind: p.role.kind(), first_lba: p.first_lba, last_lba: p.last_lba, name: p.role.name() })
            .collect()
    }
}

/// Acha a partição de `role` entre as de uma GPT lida do disco: nome e GUID de tipo têm de bater.
pub fn find_role(parts: &[crate::Partition], role: Role) -> Option<Planned> {
    parts
        .iter()
        .find(|p| p.name == role.name() && p.kind == crate::Kind::Gpt(role.kind()))
        .map(|p| Planned { role, first_lba: p.first_lba, last_lba: p.last_lba })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    /// O disco não comporta ESP + controle + 2 slots + dados mínimos: setores que faltam.
    TooSmall { need: u64, have: u64 },
    /// Imagem do sistema vazia.
    EmptyImage,
}

impl core::fmt::Display for PlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PlanError::TooSmall { need, have } => {
                write!(f, "disco pequeno demais: precisa de {} MiB, tem {} MiB", need.div_ceil(2048), have / 2048)
            }
            PlanError::EmptyImage => write!(f, "imagem do sistema vazia"),
        }
    }
}

fn align_up(v: u64) -> u64 {
    v.div_ceil(ALIGN) * ALIGN
}

/// Tamanho de cada slot para uma imagem de `image_len` bytes: o dobro da imagem (cabe a próxima
/// geração), no mínimo 16 MiB, alinhado.
pub fn slot_sectors(image_len: u64) -> u64 {
    align_up((2 * image_len).div_ceil(SECTOR as u64)).max(MIN_SLOT_SECTORS)
}

/// Planeja o disco de `total_sectors` setores para uma imagem do sistema de `image_len` bytes.
pub fn plan(total_sectors: u64, image_len: u64) -> Result<Layout, PlanError> {
    if image_len == 0 {
        return Err(PlanError::EmptyImage);
    }
    let slot = slot_sectors(image_len);
    // A primeira partição começa em 1 MiB (alinhada e depois da GPT primária).
    let start = ALIGN.max(align_up(GPT_FIRST_USABLE));
    let used = ESP_SECTORS + CONTROL_SECTORS + 2 * slot;
    let need = start + used + MIN_DATA_SECTORS + BACKUP_SECTORS;
    if total_sectors < need {
        return Err(PlanError::TooSmall { need, have: total_sectors });
    }
    let usable_end = total_sectors - BACKUP_SECTORS; // primeiro setor que a GPT reserva ocupa
    let mut at = start;
    let mut parts = Vec::new();
    for (role, len) in [(Role::Esp, ESP_SECTORS), (Role::Control, CONTROL_SECTORS), (Role::SlotA, slot), (Role::SlotB, slot)] {
        parts.push(Planned { role, first_lba: at, last_lba: at + len - 1 });
        at += len;
    }
    // O `/data` toma o resto, terminando num limite de 1 MiB.
    let data_end = usable_end / ALIGN * ALIGN;
    parts.push(Planned { role: Role::Data, first_lba: at, last_lba: data_end - 1 });
    Ok(Layout { total_sectors, parts })
}

#[cfg(test)]
mod tests {
    use alloc::string::{String, ToString};
    use alloc::vec;

    use super::*;
    use crate::{Kind, Table, build_gpt, gpt_blocks, read_table};

    const MIB: u64 = 2048;

    #[test]
    fn plan_is_aligned_ordered_and_inside_the_disk() {
        for (disk_mib, image_mib) in [(512u64, 49u64), (1024, 49), (4096, 120), (300, 4)] {
            let l = plan(disk_mib * MIB, image_mib * 1024 * 1024).unwrap();
            assert_eq!(l.parts.len(), 5);
            let mut prev_end = GPT_FIRST_USABLE - 1;
            for p in &l.parts {
                assert_eq!(p.first_lba % ALIGN, 0, "{:?} desalinhada", p.role);
                assert!(p.first_lba > prev_end, "{:?} sobrepõe", p.role);
                assert!(p.last_lba >= p.first_lba);
                prev_end = p.last_lba;
            }
            assert!(prev_end < l.total_sectors - BACKUP_SECTORS);
            // Os slots cabem o dobro da imagem e a ESP tem o tamanho certo.
            let slot = l.get(Role::SlotA).unwrap().sectors();
            assert_eq!(slot, l.get(Role::SlotB).unwrap().sectors());
            assert!(slot * 512 >= 2 * image_mib * 1024 * 1024 && slot >= MIN_SLOT_SECTORS);
            assert_eq!(l.get(Role::Esp).unwrap().sectors(), ESP_SECTORS);
            assert!(l.get(Role::Data).unwrap().sectors() >= MIN_DATA_SECTORS);
        }
    }

    #[test]
    fn data_takes_the_rest() {
        let l = plan(2048 * MIB, 49 << 20).unwrap();
        let d = l.get(Role::Data).unwrap();
        assert!(l.total_sectors - 1 - d.last_lba < ALIGN + BACKUP_SECTORS);
        assert!(d.sectors() > 1700 * MIB);
    }

    #[test]
    fn too_small_and_empty() {
        assert!(matches!(plan(200 * MIB, 49 << 20), Err(PlanError::TooSmall { .. })));
        assert_eq!(plan(4096 * MIB, 0), Err(PlanError::EmptyImage));
        // No limite exato cabe; um setor a menos, não.
        let need = match plan(1, 10 << 20) {
            Err(PlanError::TooSmall { need, .. }) => need,
            _ => unreachable!(),
        };
        assert!(plan(need, 10 << 20).is_ok());
        assert!(plan(need - 1, 10 << 20).is_err());
        assert!(PlanError::TooSmall { need: 4096, have: 2048 }.to_string().contains("2 MiB"));
    }

    #[test]
    fn roles_round_trip() {
        for r in [Role::Esp, Role::Control, Role::SlotA, Role::SlotB, Role::Data] {
            assert_eq!(Role::from_name(r.name()), Some(r));
        }
        assert_eq!(Role::from_name("outro"), None);
        assert_ne!(SORA_CONTROL, SORA_SLOT);
        assert_ne!(SORA_SLOT, SORA_DATA);
    }

    fn written(l: &Layout, disk: Guid) -> Vec<u8> {
        let mut img = vec![0u8; l.total_sectors as usize * 512];
        build_gpt(&mut img, disk, &l.gpt_parts());
        img
    }

    #[test]
    fn gpt_reads_back_with_the_planned_partitions() {
        let l = plan(600 * MIB, 20 << 20).unwrap();
        let disk = Guid::parse("11111111-2222-3333-4444-555555555555");
        let img = written(&l, disk);
        let table = read_table(l.total_sectors, |lba, n| Ok::<_, String>(img[lba as usize * 512..(lba as usize + n as usize) * 512].to_vec())).unwrap();
        let Table::Gpt { disk: d, partitions } = table else { panic!("esperava GPT") };
        assert_eq!(d, disk);
        assert_eq!(partitions.len(), 5);
        for (p, planned) in partitions.iter().zip(&l.parts) {
            assert_eq!((p.first_lba, p.last_lba), (planned.first_lba, planned.last_lba));
            assert_eq!(p.name, planned.role.name());
        }
        assert_eq!(partitions[0].kind, Kind::Gpt(crate::EFI_SYSTEM));
    }

    #[test]
    fn blocks_match_build_gpt_and_have_valid_crcs() {
        let l = plan(600 * MIB, 20 << 20).unwrap();
        let disk = Guid::parse("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
        let g = gpt_blocks(l.total_sectors, disk, &l.gpt_parts());
        assert_eq!(g.primary.len(), 33 * 512);
        assert_eq!(g.backup.len(), 33 * 512);
        assert_eq!(g.backup_lba, l.total_sectors - 1 - 32);
        let img = written(&l, disk);
        assert_eq!(&img[..512], &g.mbr[..]);
        assert_eq!(&img[512..512 + g.primary.len()], &g.primary[..]);
        let at = g.backup_lba as usize * 512;
        assert_eq!(&img[at..at + g.backup.len()], &g.backup[..]);
        // CRC do cabeçalho primário confere (campo zerado durante o cálculo).
        let mut h = g.primary[..92].to_vec();
        let stored = u32::from_le_bytes(h[16..20].try_into().unwrap());
        h[16..20].fill(0);
        assert_eq!(crate::crc32(&h), stored);
        // Cada partição tem um GUID único distinto.
        let entries = &g.primary[512..];
        let uniques: Vec<&[u8]> = (0..5).map(|i| &entries[i * 128 + 16..i * 128 + 32]).collect();
        for i in 0..5 {
            for j in i + 1..5 {
                assert_ne!(uniques[i], uniques[j]);
            }
        }
    }

    #[test]
    fn backup_header_mirrors_the_primary() {
        let l = plan(600 * MIB, 20 << 20).unwrap();
        let g = gpt_blocks(l.total_sectors, Guid::parse("11111111-2222-3333-4444-555555555555"), &l.gpt_parts());
        let (p, b) = (&g.primary[..92], &g.backup[g.backup.len() - 512..][..92]);
        // current/backup trocados, mesmo disco e mesmas entradas (CRC igual).
        assert_eq!(p[24..32], b[32..40]);
        assert_eq!(p[32..40], b[24..32]);
        assert_eq!(p[56..72], b[56..72]);
        assert_eq!(p[88..92], b[88..92]);
        assert_eq!(u64::from_le_bytes(b[72..80].try_into().unwrap()), g.backup_lba);
        assert_eq!(&g.primary[512..], &g.backup[..g.backup.len() - 512]);
    }

    #[test]
    fn find_role_reads_back_what_plan_wrote() {
        let l = plan(600 * MIB, 20 << 20).unwrap();
        let mut img = vec![0u8; (600 * MIB) as usize * SECTOR];
        let n = img.len();
        let g = gpt_blocks((n / SECTOR) as u64, Guid::parse("11111111-2222-3333-4444-555555555555"), &l.gpt_parts());
        img[..512].copy_from_slice(&g.mbr);
        img[512..512 + g.primary.len()].copy_from_slice(&g.primary);
        let Table::Gpt { partitions, .. } = crate::read_table(l.total_sectors, |lba, c| {
            Ok(img[lba as usize * SECTOR..(lba as usize + c as usize) * SECTOR].to_vec())
        })
        .unwrap() else {
            panic!("esperava GPT")
        };
        for role in [Role::Esp, Role::Control, Role::SlotA, Role::SlotB, Role::Data] {
            assert_eq!(find_role(&partitions, role), l.get(role).copied(), "{role:?}");
        }
        // Mesmo nome com outro tipo não vale.
        let mut forged = partitions.clone();
        forged[1].kind = crate::Kind::Gpt(SORA_DATA);
        assert_eq!(find_role(&forged, Role::Control), None);
    }
}
