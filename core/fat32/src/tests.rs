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
    assert_eq!(fs.read_file("/naoexiste"), Err(Error::InvalidName)); // 9 letras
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
