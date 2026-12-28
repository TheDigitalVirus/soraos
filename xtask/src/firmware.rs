//! `cargo xtask firmware`: the firmware files that devices need and the tree does not hold
//! (ADR-056). Each is fetched once with the host's curl into `firmware/`, which git ignores,
//! and goes into the system images built after. A file whose SHA-256 is not the pinned one
//! is never used.

use std::path::Path;
use std::process::{Command, ExitCode};

use sora_crypto::hash::{Hash, Sha256};

struct File {
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
}

/// MediaTek's image for the MT7601U, from linux-firmware. Its license, which lets it be
/// copied as it is, is in `assets/lib/firmware/` and goes into the images with it.
const FILES: &[File] = &[File {
    name: "mt7601u.bin",
    url: "https://raw.githubusercontent.com/endlessm/linux-firmware/master/mediatek/mt7601u.bin",
    sha256: "4511b1d840e22aea2bf5fdca419c91c0d94cbfb291b9ac4f8be6d9100d1a7046",
}];

const DIR: &str = "firmware";

fn digest(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_checked(path: &Path, file: &File) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let found = digest(&bytes);
    if found != file.sha256 {
        return Err(format!(
            "{}: SHA-256 {found}, expected {} (delete it and run `cargo xtask firmware`)",
            path.display(),
            file.sha256
        ));
    }
    Ok(bytes)
}

/// The fetched files, as `(path in the image, bytes)`. One that was never fetched is left
/// out: the system then says so when the device is there.
pub fn image_files(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found = Vec::new();
    for file in FILES {
        let path = root.join(DIR).join(file.name);
        if path.exists() {
            found.push((
                format!("lib/firmware/{}", file.name),
                read_checked(&path, file)?,
            ));
        }
    }
    Ok(found)
}

fn fetch(root: &Path, file: &File) -> Result<(), String> {
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(file.name);
    if path.exists() && read_checked(&path, file).is_ok() {
        println!("{}: already there", path.display());
        return Ok(());
    }
    let part = dir.join(format!("{}.part", file.name));
    let status = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "120", "-o"])
        .arg(&part)
        .arg(file.url)
        .status()
        .map_err(|e| format!("curl: {e}"))?;
    let checked = if status.success() {
        read_checked(&part, file)
    } else {
        Err(format!("{}: download failed", file.url))
    };
    match checked {
        Ok(_) => std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    }
    println!("{}: fetched and verified", path.display());
    Ok(())
}

pub fn main(args: &[String]) -> Result<ExitCode, String> {
    if !args.is_empty() {
        return Err("`firmware` takes no arguments".into());
    }
    let root = crate::root();
    for file in FILES {
        fetch(&root, file)?;
    }
    Ok(ExitCode::SUCCESS)
}
