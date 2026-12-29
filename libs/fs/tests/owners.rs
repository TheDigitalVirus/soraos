//! Owners, groups and modes: kept across remounts, set with the file, and a volume that holds
//! them opens read-only for a sora-fs that would drop them.

mod common;
use common::*;

use sora_fs::*;

#[test]
fn new_files_are_roots_unless_said() {
    let mut fs = new_fs(MIB);
    let f = fs.create(ROOT_INO, "f", Kind::File).unwrap();
    let d = fs.mkdir(ROOT_INO, "d").unwrap();
    let st = fs.stat(f).unwrap();
    assert_eq!((st.uid, st.gid, st.mode), (0, 0, 0o644));
    let st = fs.stat(d).unwrap();
    assert_eq!((st.uid, st.gid, st.mode), (0, 0, 0o755));
}

#[test]
fn owner_and_mode_survive_a_remount() {
    let mut fs = new_fs(MIB);
    let key = fs
        .create_as(
            ROOT_INO,
            "key",
            Kind::File,
            Attr {
                mode: 0o600,
                uid: 1000,
                gid: 1001,
            },
        )
        .unwrap();
    let f = fs.create(ROOT_INO, "f", Kind::File).unwrap();
    fs.set_owner(f, 65535, 7).unwrap();
    fs.set_mode(f, 0o1750).unwrap();
    // A change of something else keeps them.
    fs.write_at(f, 0, &[1; 5000]).unwrap();
    fs.rename(ROOT_INO, "f", ROOT_INO, "g").unwrap();
    let mut fs = remount(fs);
    assert_fsck(&mut fs, "owners");
    let st = fs.stat(key).unwrap();
    assert_eq!((st.uid, st.gid, st.mode), (1000, 1001, 0o600));
    let st = fs.stat(f).unwrap();
    assert_eq!((st.uid, st.gid, st.mode), (65535, 7, 0o1750));
}

/// The file is never there with another owner or mode, whatever commit the power leaves.
#[test]
fn a_file_is_made_with_its_owner_in_one_step() {
    let mut fs = new_fs(MIB);
    fs.sync().unwrap();
    let seq = fs.statfs().seq;
    fs.create_as(
        ROOT_INO,
        "key",
        Kind::File,
        Attr {
            mode: 0o600,
            uid: 5,
            gid: 6,
        },
    )
    .unwrap();
    assert_eq!(
        fs.statfs().seq,
        seq,
        "no commit between making the file and giving it away"
    );
}

#[test]
fn lookup_asks_about_the_directory_first() {
    let mut fs = new_fs(MIB);
    let d = fs
        .create_as(
            ROOT_INO,
            "d",
            Kind::Dir,
            Attr {
                mode: 0o700,
                uid: 8,
                gid: 9,
            },
        )
        .unwrap();
    let f = fs.create(d, "f", Kind::File).unwrap();
    let seen = |st: &Stat| (st.ino, st.uid, st.gid, st.mode) == (d, 8, 9, 0o700);
    assert_eq!(fs.lookup_if(d, "f", seen), Ok(Some(f)));
    assert_eq!(fs.lookup_if(d, "f", |_| false), Ok(None));
    // A refusal says nothing about what is in the directory.
    assert_eq!(fs.lookup_if(d, "nothing", |_| false), Ok(None));
    assert_eq!(fs.lookup_if(d, "nothing", |_| true), Err(Error::NotFound));
    assert_eq!(fs.lookup_if(f, "x", |_| true), Err(Error::NotDir));
}

/// Superblock bytes 16..20 are the read-only-compatible features, the same since version 1:
/// bit 0 says the inodes hold owners, which a sora-fs that does not know would write as zero.
#[test]
fn the_volume_says_it_holds_owners() {
    let dev = MemDevice::new(4 * MIB);
    format(&dev, &FormatOptions::default()).unwrap();
    let flag = |dev: &MemDevice| {
        let mut last = (0u64, 0u32);
        dev.with_image(|v| {
            for slot in 0..2 {
                let b = &v[slot * 4096..(slot + 1) * 4096];
                if b[..4] == *b"vibe" {
                    let seq = u64::from_le_bytes(b[40..48].try_into().unwrap());
                    let ro = u32::from_le_bytes(b[16..20].try_into().unwrap());
                    if seq > last.0 {
                        last = (seq, ro);
                    }
                }
            }
        });
        last
    };
    assert_eq!(flag(&dev), (1, 1));
    let mut fs = Fs::mount(dev, MountOptions::default()).unwrap();
    fs.create(ROOT_INO, "f", Kind::File).unwrap();
    let dev = fs.unmount().unwrap();
    assert_eq!(flag(&dev), (2, 1));
}
