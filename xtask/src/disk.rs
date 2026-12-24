//! Disk images: scratch disks for tests, the persistent disk `cargo xtask run` attaches by
//! default, and the `cargo xtask disk` passthrough to the `vibefs` host tool (all under
//! `target/vibeos/`).

use std::path::{Path, PathBuf};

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
    let dir = crate::root().join("target").join("vibeos");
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
    for d in disks {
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

/// `target/vibeos/disk.img`: the persistent disk `run` attaches unless `--disk`/`--no-disk`.
pub fn default_disk_path() -> PathBuf {
    crate::root().join("target").join("vibeos").join("disk.img")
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

Inspects or changes a sora-fs disk image from the host (default: target/vibeos/disk.img,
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
