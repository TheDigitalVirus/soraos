use alloc::vec;
use alloc::vec::Vec;

use super::*;

struct MemDisk(Vec<u8>);

impl BlockDevice for MemDisk {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError> {
        let at = lba as usize * SECTOR;
        buf.copy_from_slice(self.0.get(at..at + buf.len()).ok_or(IoError)?);
        Ok(())
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), IoError> {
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

fn fresh() -> Fat32<MemDisk> {
    let mut d = MemDisk(vec![0; 40 * 1024 * 1024]);
    format(&mut d, "SORADATA", 0x1234_5678).unwrap();
    Fat32::mount(d).unwrap()
}

#[test]
fn format_and_mount() {
    let mut fs = fresh();
    assert_eq!(fs.label(), "SORADATA");
    assert!(fs.list("/").unwrap().is_empty());
    assert!(fs.free_clusters().unwrap() > 65_000);
}

#[test]
fn rejects_small_and_non_fat() {
    let mut small = MemDisk(vec![0; 8 * 1024 * 1024]);
    assert!(matches!(
        format(&mut small, "X", 1),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(Fat32::mount(small).err(), Some(Error::NotFat32));
}

#[test]
fn write_read_small_and_large() {
    let mut fs = fresh();
    fs.write_file("/hello.txt", b"ola, soraos").unwrap();
    assert_eq!(fs.read_file("/HELLO.TXT").unwrap(), b"ola, soraos");

    let big: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
    fs.write_file("/big.bin", &big).unwrap();
    assert_eq!(fs.read_file("/big.bin").unwrap(), big);

    fs.write_file("/empty", b"").unwrap();
    assert_eq!(fs.read_file("/empty").unwrap(), b"");
}

#[test]
fn overwrite_frees_old_clusters() {
    let mut fs = fresh();
    let before = fs.free_clusters().unwrap();
    fs.write_file("/a.bin", &vec![1u8; 50_000]).unwrap();
    fs.write_file("/a.bin", &vec![2u8; 600]).unwrap();
    assert_eq!(fs.read_file("/a.bin").unwrap(), vec![2u8; 600]);
    assert_eq!(fs.free_clusters().unwrap(), before - 2); // 600 B = 2 clusters de 512
    fs.remove("/a.bin").unwrap();
    assert_eq!(fs.free_clusters().unwrap(), before);
}

#[test]
fn directories() {
    let mut fs = fresh();
    fs.mkdir("/etc").unwrap();
    fs.mkdir("/etc/sora").unwrap();
    fs.write_file("/etc/sora/cfg.ini", b"x=1").unwrap();
    assert_eq!(fs.read_file("/etc/sora/cfg.ini").unwrap(), b"x=1");

    let root = fs.list("/").unwrap();
    assert_eq!(root.len(), 1);
    assert!(root[0].is_dir && root[0].name == "etc");
    let sub = fs.list("/etc/sora").unwrap();
    assert_eq!(sub[0].name, "cfg.ini");
    assert_eq!(sub[0].size, 3);

    assert_eq!(fs.mkdir("/etc"), Err(Error::AlreadyExists));
    assert_eq!(fs.remove("/etc/sora"), Err(Error::DirectoryNotEmpty));
    assert_eq!(fs.read_file("/etc"), Err(Error::IsADirectory));
    assert_eq!(fs.write_file("/etc", b"x"), Err(Error::IsADirectory));
    assert_eq!(fs.write_file("/nada/x.txt", b"x"), Err(Error::NotFound));
    assert_eq!(fs.list("/etc/sora/cfg.ini"), Err(Error::NotADirectory));

    fs.remove("/etc/sora/cfg.ini").unwrap();
    fs.remove("/etc/sora").unwrap();
    assert!(fs.list("/etc").unwrap().is_empty());
}

#[test]
fn directory_grows_beyond_one_cluster() {
    let mut fs = fresh();
    // 512 B por cluster = 16 entradas; 40 arquivos forçam a raiz a crescer.
    for i in 0..40 {
        fs.write_file(&alloc::format!("/f{i}.txt"), &[i as u8])
            .unwrap();
    }
    assert_eq!(fs.list("/").unwrap().len(), 40);
    assert_eq!(fs.read_file("/f39.txt").unwrap(), [39]);
    // slot de entrada removida é reaproveitado
    fs.remove("/f3.txt").unwrap();
    fs.write_file("/novo.txt", b"n").unwrap();
    assert_eq!(fs.list("/").unwrap().len(), 40);
}

#[test]
fn invalid_names() {
    let mut fs = fresh();
    for bad in [
        "/nome-longo-demais.txt",
        "/a.text",
        "/.oculto",
        "/a b",
        "/",
        "/ç.txt",
    ] {
        assert!(fs.write_file(bad, b"x").is_err(), "{bad}");
    }
    assert_eq!(fs.read_file("/nada"), Err(Error::NotFound));
    // Nome que não cabe em 8.3 pode ser um nome longo: procurado, não encontrado.
    assert_eq!(fs.read_file("/naoexiste"), Err(Error::NotFound));
}

#[test]
fn persists_across_remount() {
    let mut fs = fresh();
    fs.mkdir("/data").unwrap();
    fs.write_file("/data/boot.cnt", b"7").unwrap();
    let disk = fs.into_inner();
    let mut fs = Fat32::mount(disk).unwrap();
    assert_eq!(fs.read_file("/data/boot.cnt").unwrap(), b"7");
}

#[test]
fn full_disk_reports_no_space_and_rolls_back() {
    let mut fs = fresh();
    let free = fs.free_clusters().unwrap() as usize;
    let too_big = vec![0u8; (free + 10) * 512];
    assert_eq!(fs.write_file("/huge", &too_big), Err(Error::NoSpace));
    assert_eq!(fs.free_clusters().unwrap() as usize, free);
    assert!(!fs.exists("/huge").unwrap());
}

#[test]
fn rescue_image_has_known_files() {
    let img = crate::testimg::rescue_image();
    assert_eq!(&img[..8], crate::testimg::MAGIC);
    let part = img[crate::testimg::PART_START as usize * SECTOR..].to_vec();
    let mut fs = Fat32::mount(MemDisk(part)).unwrap();
    assert_eq!(fs.label(), "SORARESC");
    assert_eq!(fs.read_file("/docs/nota.txt").unwrap(), b"ola do disco\n");
    assert_eq!(
        fs.read_file("/docs/grande.bin").unwrap(),
        crate::testimg::big_file()
    );
    let names: Vec<_> = fs.list("/").unwrap().into_iter().map(|e| e.name).collect();
    assert!(names.contains(&"leiame.txt".into()) && names.contains(&"vazio".into()));
    // Nomes longos: listados e aceitos nos caminhos (sem diferença de maiúsculas).
    let root = fs.list("/").unwrap();
    let leia = root.iter().find(|e| e.name == "leiame.txt").unwrap();
    assert_eq!(leia.long_name.as_deref(), Some("Leia-me primeiro.txt"));
    assert_eq!(
        fs.read_file("/documentos importantes/nota.txt").unwrap(),
        b"ola do disco\n"
    );
    assert_eq!(
        fs.read_file("/Leia-me primeiro.txt").unwrap(),
        b"disco de teste do SORAOS\n"
    );
    assert_eq!(root.iter().filter(|e| e.name == "docs").count(), 1);
}

#[test]
fn lfn_entries_roundtrip_and_orphans_ignored() {
    let mut fs = fresh();
    fs.write_file("/a.txt", b"x").unwrap();
    fs.set_long_name("/a.txt", "um nome bem comprido para tres partes.txt")
        .unwrap();
    let e = fs.list("/").unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(
        e[0].long_name.as_deref(),
        Some("um nome bem comprido para tres partes.txt")
    );
    // Removendo pelo nome 8.3, as entradas LFN órfãs não viram nome de outra entrada.
    fs.remove("/a.txt").unwrap();
    fs.write_file("/b.txt", b"y").unwrap();
    let e = fs.list("/").unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(
        (e[0].name.as_str(), e[0].long_name.as_deref()),
        ("b.txt", None)
    );
}

/// Disco em memória que conta operações (para garantir o agrupamento).
struct Counting {
    disk: MemDisk,
    reads: usize,
    writes: usize,
}

impl BlockDevice for Counting {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError> {
        self.reads += 1;
        self.disk.read(lba, buf)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), IoError> {
        self.writes += 1;
        self.disk.write(lba, buf)
    }
    fn sectors(&self) -> u64 {
        self.disk.sectors()
    }
}

#[test]
fn big_file_uses_few_disk_operations() {
    let mut d = MemDisk(vec![0; 40 * 1024 * 1024]);
    format(&mut d, "SORADATA", 1).unwrap();
    let mut fs = Fat32::mount(Counting {
        disk: d,
        reads: 0,
        writes: 0,
    })
    .unwrap();
    let data: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
    fs.write_file("/grande.bin", &data).unwrap();
    let (r, w) = (fs.dev.reads, fs.dev.writes);
    // 586 clusters de 512 B: antes ~6000 operações; agora blocos de 64 setores
    // e a FAT gravada uma vez por setor tocado (2 cópias).
    assert!(w < 40, "{w} escritas");
    assert!(r < 40, "{r} leituras");
    fs.dev.reads = 0;
    assert_eq!(fs.read_file("/grande.bin").unwrap(), data);
    assert!(fs.dev.reads < 30, "{} leituras", fs.dev.reads);
    // Tudo chegou ao disco (FAT descarregada): remontar e ler de novo.
    let Counting { disk, .. } = fs.into_inner();
    let mut fs = Fat32::mount(disk).unwrap();
    assert_eq!(fs.read_file("/grande.bin").unwrap(), data);
    fs.remove("/grande.bin").unwrap();
    let free_before = fs.free_clusters().unwrap();
    let mut fs = Fat32::mount(fs.into_inner()).unwrap();
    assert_eq!(fs.free_clusters().unwrap(), free_before);
}

#[test]
fn long_names_are_created_with_a_short_alias() {
    let mut fs = fresh();
    fs.mkdir("/boot").unwrap();
    fs.write_file_long("/boot/kernel-x86_64", b"KERNEL")
        .unwrap();
    fs.write_file_long("/boot/kernel-x86_64.old", b"VELHO")
        .unwrap();
    fs.write_file_long("/boot/boot.json", b"{}").unwrap();
    // Lido pelo nome longo (sem diferença de maiúsculas), com nome 8.3 de substituição único.
    assert_eq!(fs.read_file("/boot/kernel-x86_64").unwrap(), b"KERNEL");
    assert_eq!(fs.read_file("/boot/KERNEL-X86_64.OLD").unwrap(), b"VELHO");
    let list = fs.list("/boot").unwrap();
    let k = list
        .iter()
        .find(|e| e.long_name.as_deref() == Some("kernel-x86_64"))
        .unwrap();
    assert_eq!(k.name, "kernel~1");
    let o = list
        .iter()
        .find(|e| e.long_name.as_deref() == Some("kernel-x86_64.old"))
        .unwrap();
    assert_eq!(o.name, "kernel~1.old");
    // Nome 8.3 válido não ganha nome longo.
    let j = list.iter().find(|e| e.name == "boot.jso");
    assert!(
        j.is_none(),
        "boot.json tem extensão de 4 letras: precisa de nome longo"
    );
    assert!(
        list.iter()
            .any(|e| e.long_name.as_deref() == Some("boot.json"))
    );
    fs.write_file_long("/boot/ok.bin", b"1").unwrap();
    assert_eq!(
        fs.list("/boot")
            .unwrap()
            .iter()
            .find(|e| e.name == "ok.bin")
            .unwrap()
            .long_name,
        None
    );
}

#[test]
fn long_name_overwrite_and_survive_remount() {
    let mut fs = fresh();
    fs.write_file_long("/um-arquivo-comprido.txt", b"v1")
        .unwrap();
    let free = fs.free_clusters().unwrap();
    fs.write_file_long("/um-arquivo-comprido.txt", b"versao dois")
        .unwrap();
    assert_eq!(
        fs.read_file("/um-arquivo-comprido.txt").unwrap(),
        b"versao dois"
    );
    assert_eq!(
        fs.free_clusters().unwrap(),
        free,
        "substituir não vaza clusters"
    );
    assert_eq!(fs.list("/").unwrap().len(), 1, "continua uma só entrada");
    let mut fs = Fat32::mount(fs.into_inner()).unwrap();
    assert_eq!(
        fs.read_file("/um-arquivo-comprido.txt").unwrap(),
        b"versao dois"
    );
    assert_eq!(
        fs.list("/").unwrap()[0].long_name.as_deref(),
        Some("um-arquivo-comprido.txt")
    );
    assert!(
        fs.write_file_long("/a/b\\c-nome-comprido.txt", b"x")
            .is_err()
    );
    assert_eq!(fs.write_file_long("/", b"x"), Err(Error::InvalidName));
}

#[test]
fn many_long_names_in_one_directory_get_distinct_aliases() {
    let mut fs = fresh();
    for i in 0..30 {
        fs.write_file_long(&alloc::format!("/arquivo-comprido-{i}.dat"), &[i as u8])
            .unwrap();
    }
    for i in 0..30 {
        assert_eq!(
            fs.read_file(&alloc::format!("/arquivo-comprido-{i}.dat"))
                .unwrap(),
            [i as u8]
        );
    }
    let names: alloc::collections::BTreeSet<_> =
        fs.list("/").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names.len(), 30);
}

#[test]
fn esp_sized_volume_formats_and_holds_a_kernel() {
    // 128 MiB (o tamanho da ESP do instalador): formata e guarda um arquivo de alguns MiB.
    let mut d = MemDisk(vec![0; 128 * 1024 * 1024]);
    format(&mut d, "SORA-ESP", 0xC0FFEE).unwrap();
    let mut fs = Fat32::mount(d).unwrap();
    fs.mkdir("/EFI").unwrap();
    fs.mkdir("/EFI/BOOT").unwrap();
    let kernel: Vec<u8> = (0..6 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    fs.write_file("/EFI/BOOT/BOOTX64.EFI", b"MZ-bootloader")
        .unwrap();
    fs.write_file_long("/kernel-x86_64", &kernel).unwrap();
    assert_eq!(fs.read_file("/kernel-x86_64").unwrap(), kernel);
    assert_eq!(
        fs.read_file("/EFI/BOOT/BOOTX64.EFI").unwrap(),
        b"MZ-bootloader"
    );
}
