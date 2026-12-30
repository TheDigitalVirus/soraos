//! Disk images: scratch disks for tests, the persistent disk `cargo xtask run` attaches by
//! default, and the `cargo xtask disk` passthrough to the `sorafs` host tool (all under
//! `target/soraos/`).

use std::path::{Path, PathBuf};

use crate::gpt;
use crate::qemu::{DiskBus, Drive, PcDisk};

/// Size of the writable test disk (`vda`).
pub const TEST_DISK_MIB: u64 = 16;
/// Size of the read-only test disk (`vdb`).
pub const RO_DISK_KIB: u64 = 64;

/// Byte `i` of the read-only test disk (the kernel test checks it).
pub fn ro_pattern(i: u64) -> u8 {
    (i.wrapping_mul(31) ^ (i >> 9)) as u8
}

/// Size of the blank filesystem test disk (`vdc`, mounted at `/data` with `data=vdc`).
pub const TEST_FS_DISK_MIB: u64 = 64;

/// Fresh scratch disks for `cargo xtask test`: a zeroed writable one, a read-only one with
/// a known pattern, and a blank one the kernel formats and mounts at `/data` (`data=vdc`).
pub fn test_drives() -> Result<Vec<Drive>, String> {
    let dir = crate::root().join("target").join("soraos");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let rw = dir.join("test-disk.img");
    let f = std::fs::File::create(&rw).map_err(|e| format!("{}: {e}", rw.display()))?;
    f.set_len(TEST_DISK_MIB << 20).map_err(|e| e.to_string())?;
    let ro = dir.join("test-disk-ro.img");
    let data: Vec<u8> = (0..RO_DISK_KIB * 1024).map(ro_pattern).collect();
    std::fs::write(&ro, data).map_err(|e| format!("{}: {e}", ro.display()))?;
    let fsd = dir.join("test-fs.img");
    let f = std::fs::File::create(&fsd).map_err(|e| format!("{}: {e}", fsd.display()))?;
    f.set_len(TEST_FS_DISK_MIB << 20)
        .map_err(|e| e.to_string())?;
    Ok(vec![
        Drive {
            path: rw,
            read_only: false,
        },
        Drive {
            path: ro,
            read_only: true,
        },
        Drive {
            path: fsd,
            read_only: false,
        },
    ])
}

/// Size of each NVMe, SATA and USB test disk.
const TEST_PC_DISK_MIB: u64 = 16;
/// The kernel's disk test only writes to disks whose serial number starts so
/// (`drivers/disk_tests.rs`), and leaves the mark in their last 4 KiB.
const TEST_SERIAL: &str = "sora-test";
/// The sector of this byte is bad: QEMU fails every access to it.
const BAD_BYTE: u64 = 12 << 20;
const TEST_MARK: &[u8] = b"sora-disk-mark\n\0";

/// Fresh blank disks under `dir`: `nvme0n1` with 512-byte blocks, `nvme1n1` with 4 KiB, the
/// SATA disks `sda` and `sdb`, and the USB sticks `usb0` (on a root port) and `usb1` (behind
/// a hub, with 4 KiB blocks).
pub fn test_pc_disks(dir: &Path) -> Result<Vec<PcDisk>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let faults = dir.join("test-pc-faults.cfg");
    let rules: String = ["read_aio", "write_aio"]
        .iter()
        .map(|event| {
            let sector = BAD_BYTE / 512;
            format!("[inject-error]\nevent = \"{event}\"\nerrno = \"5\"\nsector = \"{sector}\"\n")
        })
        .collect();
    std::fs::write(&faults, rules).map_err(|e| format!("{}: {e}", faults.display()))?;
    [
        (DiskBus::Nvme, 512, false),
        (DiskBus::Nvme, 4096, false),
        (DiskBus::Sata, 512, false),
        (DiskBus::Sata, 512, false),
        (DiskBus::Usb, 512, false),
        (DiskBus::Usb, 4096, true),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (bus, block, behind_hub))| {
        let path = dir.join(format!("test-pc{i}.img"));
        let f = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        f.set_len(TEST_PC_DISK_MIB << 20)
            .map_err(|e| e.to_string())?;
        Ok(PcDisk {
            path,
            bus,
            block,
            behind_hub,
            serial: format!("{TEST_SERIAL}{i}"),
            faults: Some(faults.clone()),
        })
    })
    .collect()
}

/// After the tests: what the kernel wrote to those disks is in the image files.
pub fn check_pc_disks(disks: &[PcDisk]) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    for d in disks.iter().filter(|d| d.serial.starts_with(TEST_SERIAL)) {
        let path = d.path.display();
        let mut end = [0u8; 4096];
        std::fs::File::open(&d.path)
            .and_then(|mut f| {
                f.seek(SeekFrom::End(-4096))?;
                f.read_exact(&mut end)
            })
            .map_err(|e| format!("{path}: {e}"))?;
        if !end.chunks_exact(TEST_MARK.len()).all(|c| c == TEST_MARK) {
            return Err(format!(
                "{path}: the kernel's mark is not there: the {:?} disk was not written",
                d.bus
            ));
        }
    }
    Ok(())
}

/// Disks with volumes of other systems, made by their own tools (`libs/foreign/fixtures`), for
/// the guest to find below `/disks`:
///
/// - SATA, with a GPT: FAT32, ext4, NTFS, and one that says it is encrypted by BitLocker;
/// - NVMe with 4 KiB blocks and an MBR: FAT16, and ext2 in a logical partition. A sector of a
///   file on the FAT16 is bad;
/// - a USB stick that is one FAT12 volume, without partitions.
///
/// They are attached for writing, as a real disk is: [`check_other_disks`] proves that nothing
/// wrote to them.
fn other_images() -> Result<[(DiskBus, u32, Vec<u8>); 3], String> {
    const MIB: usize = 1 << 20;
    let volume = |name: &str| {
        let path = crate::root().join(format!("libs/foreign/fixtures/{name}.img.gz"));
        let gz = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        sora_flate::gzip::decompress(&gz, 64 * MIB).map_err(|e| format!("{name}: {e:?}"))
    };
    let mut locked = vec![0u8; MIB];
    locked[3..11].copy_from_slice(b"-FVE-FS-");

    // Each partition starts at a multiple of 1 MiB; the backup of the table needs the last.
    let mut gpt_disk = vec![0u8; MIB];
    let mut parts = Vec::new();
    for (name, linux, bytes) in [
        ("fat32", false, volume("fat32")?),
        ("ext4", true, volume("ext4")?),
        ("ntfs", false, volume("ntfs")?),
        ("bitlocker", false, locked),
    ] {
        let first_lba = gpt_disk.len() as u64 / 512;
        gpt_disk.extend(&bytes);
        parts.push(gpt::Partition {
            type_guid: if linux { LINUX_TYPE } else { WINDOWS_TYPE },
            guid: gpt::Guid::derived(name),
            first_lba,
            last_lba: gpt_disk.len() as u64 / 512 - 1,
            name: name.into(),
        });
        gpt_disk.resize(gpt_disk.len().next_multiple_of(MIB), 0);
    }
    gpt_disk.resize(gpt_disk.len() + MIB, 0);
    let sectors = gpt_disk.len() as u64 / 512;
    for (lba, bytes) in gpt::build(sectors, gpt::Guid::derived("other disk"), &parts) {
        gpt_disk[lba as usize * 512..][..bytes.len()].copy_from_slice(&bytes);
    }

    let (fat16, mut ext2) = (volume("fat16")?, volume("ext2")?);
    damage_photos(&mut ext2)?;
    lose_block(&mut ext2)?;
    let mut mbr_disk = vec![0u8; MIB];
    mbr_disk.extend(&fat16);
    // The logical partition is described by a sector of its own, at the start of the extended
    // one, relative to it.
    let extended = mbr_disk.len();
    mbr_disk.resize(extended + MIB, 0);
    mbr_disk.extend(&ext2);
    let mut entry = |table: usize, slot: usize, ty: u8, start: usize, len: usize| {
        let e = &mut mbr_disk[table + 446 + 16 * slot..][..16];
        e[4] = ty;
        e[8..12].copy_from_slice(&((start / 4096) as u32).to_le_bytes());
        e[12..16].copy_from_slice(&((len / 4096) as u32).to_le_bytes());
        mbr_disk[table + 510..table + 512].copy_from_slice(&[0x55, 0xaa]);
    };
    entry(0, 0, 0x0e, MIB, fat16.len());
    entry(0, 1, 0x0f, extended, MIB + ext2.len());
    entry(extended, 0, 0x83, MIB, ext2.len());
    // As a pendrive pulled out while it was in use.
    let mut fat12 = volume("fat12")?;
    fat12[37] |= 1;
    Ok([
        (DiskBus::Sata, 512, gpt_disk),
        (DiskBus::Nvme, 4096, mbr_disk),
        (DiskBus::Usb, 512, fat12),
    ])
}

/// Damages the folder `photos` of the ext2 volume: an entry in the second of its blocks (1 KiB)
/// has no length, so that those after it are lost, and one in the first has another's name.
fn damage_photos(ext2: &mut [u8]) -> Result<(), String> {
    const NAME: usize = "photo000.jpg".len();
    let is_name = |w: &[u8]| w.starts_with(b"photo") && w.ends_with(b".jpg");
    let names = ext2.windows(NAME).enumerate().filter(|(_, w)| is_name(w));
    let names: Vec<usize> = names.map(|(at, _)| at).collect();
    let in_block = |n: usize| {
        let mut blocks: Vec<usize> = names.iter().map(|at| at / 1024).collect();
        blocks.dedup();
        let block = *blocks.get(n)?;
        Some(names.iter().copied().filter(move |at| at / 1024 == block))
    };
    let pick = |block, n| in_block(block)?.nth(n);
    let (Some(broken), Some(first), Some(second), 150) =
        (pick(1, 20), pick(0, 8), pick(0, 13), names.len())
    else {
        return Err("the ext2 fixture has no folder of 150 photos".into());
    };
    ext2[broken - 4..broken - 2].fill(0); // the header of an entry ends with its name's length
    ext2.copy_within(first..first + NAME, second);
    Ok(())
}

/// Takes a block (1 KiB) out of `data/holes.bin` of the ext2 volume: in its inode are the numbers
/// of the first twelve, which follow each other, and the fourth becomes that of none.
fn lose_block(ext2: &mut [u8]) -> Result<(), String> {
    let first = ext2.chunks(1024).position(|b| b == [1; 1024]).unwrap_or(0) as u32;
    let numbers: Vec<u8> = (first..first + 12).flat_map(u32::to_le_bytes).collect();
    let mut places = (0..ext2.len()).step_by(4);
    let at = places.find(|&i| first > 0 && ext2[i..].starts_with(&numbers));
    let at = at.ok_or("the ext2 fixture has no holes.bin")?;
    ext2[at + 12..at + 16].fill(0);
    Ok(())
}

/// Partition types: Microsoft basic data, and Linux.
const WINDOWS_TYPE: gpt::Guid = gpt::Guid(
    0xebd0_a0a2,
    0xb9e5,
    0x4433,
    [0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7],
);
const LINUX_TYPE: gpt::Guid = gpt::Guid(
    0x0fc6_3daf,
    0x8483,
    0x4772,
    [0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47, 0x7d, 0xe4],
);

/// [`other_images`] as disks, made anew under `dir` (`cargo xtask run --other-disks` too).
pub fn other_disks(dir: &Path) -> Result<Vec<PcDisk>, String> {
    let images = other_images()?.into_iter().enumerate();
    images
        .map(|(i, (bus, block, bytes))| {
            let path = other_path(dir, i);
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            let faults = if bus == DiskBus::Nvme {
                // The sector 100 KiB into `data/big.bin` (`make.sh`).
                let text: Vec<u8> = (102_400..102_912).map(|i| (i % 251) as u8).collect();
                let sector = bytes.chunks(512).position(|c| c == text);
                let sector = sector.ok_or("the FAT16 fixture has no big.bin")?;
                let path = dir.join("test-other-faults.cfg");
                let rule = format!(
                    "[inject-error]\nevent = \"read_aio\"\nerrno = \"5\"\nsector = \"{sector}\"\n"
                );
                std::fs::write(&path, rule).map_err(|e| format!("{}: {e}", path.display()))?;
                Some(path)
            } else {
                None
            };
            Ok(PcDisk {
                path,
                bus,
                block,
                behind_hub: false,
                serial: format!("other-system{i}"),
                faults,
            })
        })
        .collect()
}

/// After a run with [`other_disks`]: not a byte of them changed.
pub fn check_other_disks(dir: &Path) -> Result<(), String> {
    for (i, (_, _, want)) in other_images()?.into_iter().enumerate() {
        let path = other_path(dir, i);
        let got = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if got != want {
            let at = got.iter().zip(&want).take_while(|(a, b)| a == b).count();
            return Err(format!(
                "{}: byte {at} changed: SORAOS wrote to the disk of another system",
                path.display()
            ));
        }
    }
    Ok(())
}

fn other_path(dir: &Path, i: usize) -> PathBuf {
    dir.join(format!("test-other{i}.img"))
}

/// `--disk FILE`: attach an existing image, or create an empty 64 MiB one if missing.
pub fn user_drive(path: &str) -> Result<Drive, String> {
    let p = PathBuf::from(path);
    if !p.exists() {
        let f = std::fs::File::create(&p).map_err(|e| format!("{path}: {e}"))?;
        f.set_len(64 << 20).map_err(|e| e.to_string())?;
        eprintln!("xtask: created empty 64 MiB disk image {path}");
    }
    Ok(Drive {
        path: p,
        read_only: false,
    })
}

/// Size of the default persistent disk (sparse on the host).
pub const DEFAULT_DISK_MIB: u64 = 256;

/// `target/soraos/disk.img`: the persistent disk `run` attaches unless `--disk`/`--no-disk`.
pub fn default_disk_path() -> PathBuf {
    crate::root().join("target").join("soraos").join("disk.img")
}

/// The default persistent disk, created blank (the kernel formats it on first boot) if
/// missing.
pub fn default_drive() -> Result<Drive, String> {
    let p = default_disk_path();
    if !p.exists() {
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        let f = std::fs::File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        f.set_len(DEFAULT_DISK_MIB << 20)
            .map_err(|e| e.to_string())?;
        eprintln!(
            "xtask: created blank {DEFAULT_DISK_MIB} MiB disk {} (formatted at first boot)",
            p.display()
        );
    }
    Ok(Drive {
        path: p,
        read_only: false,
    })
}

const DISK_USAGE: &str = "\
usage: cargo xtask disk [--image FILE] <command> [args]

Inspects or changes a sora-fs disk image from the host (default: target/soraos/disk.img,
the disk `cargo xtask run` attaches). Paths inside the image are absolute (`/` = /data in
the guest). Do not modify an image while QEMU is using it.

commands:
  ls [path]               list a directory
  tree [path]             show the tree
  cat <path>              print a file
  put <host-file> <path>  copy a host file in
  import <host-dir> <path> copy a host directory tree in
  get <path> <host-file>  copy a file out
  mkdir <path>            create a directory (and parents)
  rm <path>               remove a file or empty directory
  mv <from> <to>          rename
  stat <path>             show attributes
  df                      show usage
  fsck                    full consistency check (exit code 2 on errors)
  mkfs [--size N]         create a fresh formatted image (default 256M; destroys it)
  blank [--size N]        create a fresh blank image (the kernel formats it at boot)
";

/// `cargo xtask disk ...`: forwards to `sora_fs::host::cli` with the image path inserted.
pub fn main(args: &[String]) -> Result<std::process::ExitCode, String> {
    let mut img = default_disk_path();
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--image" => img = PathBuf::from(it.next().ok_or("--image needs a value")?),
            "-h" | "--help" | "help" => {
                print!("{DISK_USAGE}");
                return Ok(std::process::ExitCode::SUCCESS);
            }
            _ => rest.push(a.clone()),
        }
    }
    let Some(cmd) = rest.first().cloned() else {
        print!("{DISK_USAGE}");
        return Ok(std::process::ExitCode::FAILURE);
    };
    let size_arg = |r: &[String]| -> Result<u64, String> {
        match r.iter().position(|a| a == "--size") {
            Some(i) => r
                .get(i + 1)
                .and_then(|s| sora_fs::host::parse_size(s))
                .ok_or_else(|| "bad --size".to_string()),
            None => Ok(DEFAULT_DISK_MIB << 20),
        }
    };
    match cmd.as_str() {
        "blank" => {
            let size = size_arg(&rest)?;
            let f = std::fs::File::create(&img).map_err(|e| format!("{}: {e}", img.display()))?;
            f.set_len(size).map_err(|e| e.to_string())?;
            println!("{}: blank, {} MiB", img.display(), size >> 20);
            return Ok(std::process::ExitCode::SUCCESS);
        }
        "mkfs" => {
            let size = size_arg(&rest)?;
            let a = vec![
                "mkfs".to_string(),
                img.display().to_string(),
                "--size".into(),
                format!("{size}"),
            ];
            return Ok(exit(sora_fs::host::cli(&a)));
        }
        _ => {}
    }
    if !img.exists() {
        return Err(format!(
            "{}: no such image (`cargo xtask run` creates it; or `cargo xtask disk mkfs`)",
            img.display()
        ));
    }
    if let Ok(dev) = sora_fs::host::FileDevice::open(&img, true) {
        match sora_fs::probe(&dev) {
            Ok(sora_fs::Probe::Blank) => {
                return Err(format!(
                    "{}: blank image, not formatted yet (the kernel formats it at the first \
                     boot; or `cargo xtask disk mkfs`)",
                    img.display()
                ));
            }
            Ok(sora_fs::Probe::Other) => {
                return Err(format!("{}: not a sora-fs image", img.display()));
            }
            _ => {}
        }
    }
    // Records of the secret store (the agent's API key) are not printed or copied out
    // (terminal scrollback, stray files); `ls`/`tree`/`stat` show names, `rm` removes.
    let exports: &[usize] = match cmd.as_str() {
        "cat" | "get" => &[1],
        "mv" => &[1, 2],
        "put" | "import" => &[2],
        _ => &[],
    };
    for &i in exports {
        if rest
            .get(i)
            .is_some_and(|p| crate::agentkey::in_secret_store(p))
        {
            return Err(format!(
                "{}: the secret store is not exported by `disk {cmd}` (it holds the agent's \
                 key; `disk rm` removes a record, `run --agent-key` stores one)",
                rest[i]
            ));
        }
    }
    let mut a = vec![cmd, img.display().to_string()];
    a.extend(rest.into_iter().skip(1));
    Ok(exit(sora_fs::host::cli(&a)))
}

fn exit(code: i32) -> std::process::ExitCode {
    std::process::ExitCode::from(code.clamp(0, 255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_to_another_system_shows() {
        let dir = std::env::temp_dir().join(format!("other-disks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let disks = other_disks(&dir).unwrap();
        assert_eq!(check_other_disks(&dir), Ok(()));
        for d in &disks {
            let clean = std::fs::read(&d.path).unwrap();
            let mut b = clean.clone();
            let at = b.len() - 1;
            b[at] ^= 1;
            std::fs::write(&d.path, &b).unwrap();
            let e = check_other_disks(&dir).unwrap_err();
            assert!(e.contains(&format!("byte {at} changed")), "{e}");
            std::fs::write(&d.path, &clean[..at]).unwrap();
            assert!(check_other_disks(&dir).is_err(), "a shorter disk");
            std::fs::write(&d.path, &clean).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
