use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use sha2::Digest;
use sora_fat32::Fat32;
use sora_host_common::settings::{Layout as KbLayout, Prefs};
use sora_parts::layout::{self, PlanError, Role};
use sora_parts::{Guid, SECTOR, Table, read_table};
use sora_sysimg::boot::Control;
use sora_sysimg::{Header, build_image, public_key};

use super::*;

const SEED: [u8; 32] = [7; 32];
/// Pouco mais que o mínimo do plano (~226 MiB): o vetor só ocupa memória onde se grava.
const DISK_SECTORS: u64 = 232 * 2048;

struct Mem {
    bytes: Vec<u8>,
    writes: usize,
    /// Falha a partir da escrita de número `fail_at` (0 = nunca).
    fail_at: usize,
}

impl Mem {
    fn new(sectors: u64) -> Mem {
        Mem {
            bytes: vec![0; sectors as usize * SECTOR],
            writes: 0,
            fail_at: 0,
        }
    }
}

impl Target for Mem {
    fn sectors(&self) -> u64 {
        (self.bytes.len() / SECTOR) as u64
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
        let at = lba as usize * SECTOR;
        buf.copy_from_slice(self.bytes.get(at..at + buf.len()).ok_or(Error::Io)?);
        Ok(())
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<()> {
        assert!(
            data.len().is_multiple_of(SECTOR),
            "escrita fora de setores inteiros"
        );
        self.writes += 1;
        if self.fail_at != 0 && self.writes >= self.fail_at {
            return Err(Error::Io);
        }
        let at = lba as usize * SECTOR;
        self.bytes
            .get_mut(at..at + data.len())
            .ok_or(Error::Io)?
            .copy_from_slice(data);
        Ok(())
    }
}

fn image(generation: u64) -> Vec<u8> {
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    build_image(
        &[("/etc/a", &b"um"[..]), ("/etc/big", &big[..])],
        generation,
        &SEED,
    )
}

const DISK: Guid = Guid::parse("50524153-4F43-4E4F-4600-0000000000F1");

struct Payload {
    efi: Vec<u8>,
    kernel: Vec<u8>,
    json: Vec<u8>,
}

fn payload() -> Payload {
    Payload {
        efi: b"MZ-bootloader".to_vec(),
        kernel: (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect(),
        json: br#"{"frame_buffer":{}}"#.to_vec(),
    }
}

fn files(p: &Payload) -> Files<'_> {
    Files {
        boot_efi: &p.efi,
        kernel: &p.kernel,
        boot_json: &p.json,
    }
}

fn prefs() -> Prefs {
    Prefs {
        layout: KbLayout::BrAbnt2,
        utc_offset_min: -180,
        ..Prefs::default()
    }
}

#[test]
fn installs_and_reads_back_independently() {
    let (img, p) = (image(9), payload());
    let mut d = Mem::new(DISK_SECTORS);
    let report = install(&mut d, &files(&p), &img, &prefs(), DISK).unwrap();
    assert_eq!(
        report,
        Report {
            generation: 9,
            image_len: img.len() as u64,
            esp_files: 3
        }
    );

    // GPT com os cinco papéis, sem depender das funções de `verify`.
    let Table::Gpt { disk, partitions } = read_table(d.sectors(), |lba, n| {
        let at = lba as usize * SECTOR;
        Ok(d.bytes[at..at + n as usize * SECTOR].to_vec())
    })
    .unwrap() else {
        panic!("sem GPT")
    };
    assert_eq!(disk, DISK);
    let names: Vec<&str> = partitions.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "SORA-ESP",
            "SORABOOT",
            "SORA-SLOT-A",
            "SORA-SLOT-B",
            "SORA-DATA"
        ]
    );
    let by = |n: &str| partitions.iter().find(|p| p.name == n).unwrap().clone();

    // Slot A: a imagem inteira, que o próprio verificador do sysimg aceita.
    let a = by("SORA-SLOT-A");
    let at = a.first_lba as usize * SECTOR;
    assert_eq!(&d.bytes[at..at + img.len()], &img[..]);
    let (h, _) =
        sora_sysimg::verify_image(&d.bytes[at..at + img.len()], &[public_key(&SEED)]).unwrap();
    assert_eq!(h.generation, 9);
    // Depois do fim da imagem, só o preenchimento do último setor.
    assert!(
        d.bytes[at + img.len()..at + img.len().div_ceil(SECTOR) * SECTOR]
            .iter()
            .all(|&b| b == 0)
    );

    // Controle: setores absolutos das partições dos slots.
    let c = by("SORABOOT");
    let ctl = Control::parse(&d.bytes[c.first_lba as usize * SECTOR..][..SECTOR])
        .unwrap()
        .unwrap();
    assert_eq!(
        (ctl.slots[0].offset, ctl.slots[0].size),
        (a.first_lba, a.sectors())
    );
    let b = by("SORA-SLOT-B");
    assert_eq!(
        (
            ctl.slots[1].offset,
            ctl.slots[1].size,
            ctl.slots[1].unbootable
        ),
        (b.first_lba, b.sectors(), true)
    );
    assert_eq!(ctl.choose(), Some(0));

    // ESP: FAT32 com os nomes pedidos, inclusive os longos.
    let esp = by("SORA-ESP");
    let esp_bytes =
        d.bytes[esp.first_lba as usize * SECTOR..][..esp.sectors() as usize * SECTOR].to_vec();
    struct Ro(Vec<u8>);
    impl sora_fat32::BlockDevice for Ro {
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError> {
            let at = lba as usize * SECTOR;
            buf.copy_from_slice(self.0.get(at..at + buf.len()).ok_or(IoError)?);
            Ok(())
        }
        fn write(&mut self, _: u64, _: &[u8]) -> core::result::Result<(), IoError> {
            Err(IoError)
        }
        fn sectors(&self) -> u64 {
            (self.0.len() / SECTOR) as u64
        }
    }
    let mut fs = Fat32::mount(Ro(esp_bytes)).unwrap();
    assert_eq!(fs.read_file("/EFI/BOOT/BOOTX64.EFI").unwrap(), p.efi);
    assert_eq!(fs.read_file("/KERNEL-X86_64").unwrap(), p.kernel);
    assert_eq!(fs.read_file("/boot.json").unwrap(), p.json);
    let names: Vec<_> = fs
        .list("/")
        .unwrap()
        .into_iter()
        .filter_map(|e| e.long_name)
        .collect();
    assert!(
        names.iter().any(|n| n == "kernel-x86_64") && names.iter().any(|n| n == "boot.json"),
        "{names:?}"
    );

    // /data: vibe-fs com as preferências escolhidas.
    let data = by("SORA-DATA");
    let dev = VibePart {
        t: RefCell::new(&mut d),
        first: data.first_lba,
        sectors: data.sectors(),
    };
    assert!(matches!(vibe_fs::probe(&dev), Ok(vibe_fs::Probe::VibeFs)));
    let mut vfs = vibe_fs::Fs::mount(dev, vibe_fs::MountOptions::default()).unwrap();
    let text = vfs.read_file(SETTINGS_FILE).unwrap();
    let got = Prefs::from_text(core::str::from_utf8(&text).unwrap());
    assert_eq!(got, prefs());
}

#[test]
fn control_block_is_the_last_write() {
    let (img, p) = (image(2), payload());
    // Conta as escritas de uma instalação inteira.
    let mut full = Mem::new(DISK_SECTORS);
    install(&mut full, &files(&p), &img, &prefs(), DISK).unwrap();
    let total = full.writes;
    assert!(total > 10, "{total}");
    let layout = layout::plan(DISK_SECTORS, img.len() as u64).unwrap();
    let ctl_lba = layout.get(Role::Control).unwrap().first_lba as usize;
    // Falha em várias fases: nunca sobra um bloco de controle válido.
    for fail_at in [1, 2, total / 4, total / 2, total - 3, total - 1] {
        let mut d = Mem::new(DISK_SECTORS);
        d.fail_at = fail_at;
        assert!(
            install(&mut d, &files(&p), &img, &prefs(), DISK).is_err(),
            "fail_at {fail_at}"
        );
        let sector = &d.bytes[ctl_lba * SECTOR..][..SECTOR];
        assert!(
            sector.iter().all(|&b| b == 0),
            "controle gravado antes do fim (falha em {fail_at} de {total})"
        );
    }
    // Falhando só na última escrita (o controle), o disco não é um sistema válido.
    let mut d = Mem::new(DISK_SECTORS);
    d.fail_at = total;
    assert!(install(&mut d, &files(&p), &img, &prefs(), DISK).is_err());
    assert_eq!(
        Control::parse(&d.bytes[ctl_lba * SECTOR..][..SECTOR]),
        Ok(None)
    );
}

#[test]
fn slot_writer_accepts_any_chunking() {
    let img = image(3);
    let layout = layout::plan(DISK_SECTORS, img.len() as u64).unwrap();
    let mut whole = Mem::new(DISK_SECTORS);
    write_image(&mut whole, &layout, &img).unwrap();
    for step in [1, 7, 511, 512, 513, 4096, 70_000] {
        let mut d = Mem::new(DISK_SECTORS);
        let mut w = SlotWriter::new(&layout).unwrap();
        for c in img.chunks(step) {
            w.write(&mut d, c).unwrap();
        }
        assert_eq!(w.len(), img.len() as u64);
        assert_eq!(w.finish(&mut d).unwrap(), img.len() as u64);
        assert_eq!(d.bytes, whole.bytes, "passo {step}");
    }
}

#[test]
fn rejects_small_disks_empty_and_oversized_images() {
    let (img, p) = (image(1), payload());
    let mut small = Mem::new(100 * 2048);
    assert!(matches!(
        install(&mut small, &files(&p), &img, &prefs(), DISK),
        Err(Error::Plan(PlanError::TooSmall { .. }))
    ));
    assert_eq!(small.writes, 0, "disco pequeno demais não pode ser tocado");
    let mut d = Mem::new(DISK_SECTORS);
    assert_eq!(
        install(&mut d, &files(&p), &[], &prefs(), DISK),
        Err(Error::Image("cabeçalho inválido"))
    );
    assert_eq!(d.writes, 0);
    // Cabeçalho que diz um tamanho e dados de outro.
    assert!(matches!(
        install(&mut d, &files(&p), &img[..img.len() - 1], &prefs(), DISK),
        Err(Error::Image(_))
    ));
    // Mais bytes do que o slot comporta.
    let layout = layout::plan(DISK_SECTORS, img.len() as u64).unwrap();
    let cap = layout.get(Role::SlotA).unwrap().sectors() as usize * SECTOR;
    let mut w = SlotWriter::new(&layout).unwrap();
    assert!(matches!(
        w.write(&mut d, &vec![0u8; cap + 1]),
        Err(Error::Image(_))
    ));
}

#[test]
fn verify_catches_a_damaged_install() {
    let (img, p) = (image(4), payload());
    let mut d = Mem::new(DISK_SECTORS);
    install(&mut d, &files(&p), &img, &prefs(), DISK).unwrap();
    let layout = layout::plan(DISK_SECTORS, img.len() as u64).unwrap();
    // Outro kernel na mão de quem verifica: a ESP não confere.
    let other = Payload {
        kernel: vec![1; 10],
        ..payload()
    };
    let err = verify(&mut d, &layout, &files(&other)).unwrap_err();
    assert!(format!("{err}").contains("kernel-x86_64"), "{err}");
    // Controle apagado.
    let ctl = layout.get(Role::Control).unwrap().first_lba as usize * SECTOR;
    d.bytes[ctl..ctl + SECTOR].fill(0);
    assert!(verify(&mut d, &layout, &files(&p)).is_err());
    // GPT apagada.
    let mut d2 = Mem::new(DISK_SECTORS);
    assert!(verify(&mut d2, &layout, &files(&p)).is_err());
    let _ = Header::parse(&img).unwrap();
}

#[test]
fn finish_full_reports_hash_and_header_and_verify_slot_checks_the_disk() {
    let img = image(11);
    let layout = layout::plan(DISK_SECTORS, img.len() as u64).unwrap();
    let mut d = Mem::new(DISK_SECTORS);
    let mut w = SlotWriter::new(&layout).unwrap();
    for c in img.chunks(1000) {
        w.write(&mut d, c).unwrap();
    }
    let done = w.finish_full(&mut d).unwrap();
    assert_eq!(done.len, img.len() as u64);
    assert_eq!(done.header.map(|h| h.generation), Some(11));
    assert_eq!(
        done.sha256.as_slice(),
        sha2::Sha256::digest(&img).as_slice()
    );
    verify_slot(&mut d, &layout, done.len, &done.sha256).unwrap();
    // Um bit trocado no meio da imagem gravada.
    let at = layout.get(Role::SlotA).unwrap().first_lba as usize * SECTOR + img.len() / 2;
    d.bytes[at] ^= 1;
    assert!(verify_slot(&mut d, &layout, done.len, &done.sha256).is_err());
    // Menos de um setor: sem cabeçalho.
    let mut d2 = Mem::new(DISK_SECTORS);
    let mut w = SlotWriter::new(&layout).unwrap();
    w.write(&mut d2, b"curto").unwrap();
    assert_eq!(w.finish_full(&mut d2).unwrap().header, None);
}
