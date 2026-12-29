//! Path operations of the VFS (what the filesystem syscalls call): open with flags, mkdir,
//! unlink, rmdir, rename, stat, statfs. Paths are absolute; `.`/`..` are resolved lexically
//! (there are no symlinks, but in the volumes of other systems, which follow their own); the
//! longest mount prefix picks the filesystem. Every operation parses its paths with
//! [`UserPath::parse`] first: none of them reaches the secret store (`ACCESS`), which only
//! `super::secrets` serves.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sora_abi::{Stat, StatFs, fs as vfs, rights};
use sora_users::{Access, Cred, Mode};

use super::{
    Change, File, FileSystem, Node, Resolved, UserPath, check, is_mount_point, mount_for,
    resolve_comps, resolve_comps_open,
};
use crate::object::{Error, KResult};

const OPEN_FLAGS: u32 = vfs::READ
    | vfs::WRITE
    | vfs::CREATE
    | vfs::EXCL
    | vfs::TRUNC
    | vfs::APPEND
    | vfs::DIRECTORY
    | vfs::MODE
    | 0o7777 << 16;

/// The parent directory of a path and the final name.
pub struct Parent {
    pub fs: Arc<dyn FileSystem>,
    pub fs_id: u64,
    pub dir: Arc<dyn Node>,
    pub name: String,
}

/// Resolves everything but the last component. The path itself must not be `/` or a mount
/// point (`BUSY`).
pub fn parent(cred: &Cred, path: &UserPath) -> KResult<Parent> {
    let comps = path.comps();
    let Some((&last, dir)) = comps.split_last() else {
        return Err(Error::BUSY);
    };
    if is_mount_point(comps) {
        return Err(Error::BUSY);
    }
    let r = resolve_comps(cred, dir)?;
    if r.node.kind() != vfs::KIND_DIR {
        return Err(Error::NOT_DIR);
    }
    Ok(Parent {
        fs: r.fs,
        fs_id: r.fs_id,
        dir: r.node,
        name: String::from(last),
    })
}

/// `FS_OPEN`: returns the file object and the handle rights.
pub fn open(cred: &Cred, path: &str, flags: u32) -> KResult<(Arc<File>, u32)> {
    if flags & !OPEN_FLAGS != 0 || (flags & vfs::MODE == 0 && flags >> 16 != 0) {
        return Err(Error::INVALID);
    }
    let mode = if flags & vfs::MODE == 0 {
        None
    } else {
        Some(Mode::new((flags >> 16) as u16).ok_or(Error::INVALID)?)
    };
    let write = flags & vfs::WRITE != 0;
    if (flags & (vfs::TRUNC | vfs::APPEND) != 0 && !write)
        || (flags & vfs::EXCL != 0 && flags & vfs::CREATE == 0)
        || (flags & vfs::DIRECTORY != 0 && flags & (vfs::WRITE | vfs::CREATE) != 0)
    {
        return Err(Error::INVALID);
    }
    let up = UserPath::parse(path)?;
    let comps = up.comps();
    let excl = flags & vfs::EXCL != 0;
    // Every branch yields a node whose open is registered; from `File::open` on, the file
    // owns it and dropping it (also on the error returns below) closes it.
    let mut new = false;
    let r = if flags & vfs::CREATE != 0 {
        let p = parent(cred, &up).map_err(|e| if e == Error::BUSY { Error::IS_DIR } else { e })?;
        if p.fs.read_only() {
            // Nothing can be created, but an existing file opens as usual.
            match resolve_comps_open(cred, comps) {
                Ok(r) if excl => {
                    drop(File::open(r, comps, false));
                    return Err(Error::ALREADY_EXISTS);
                }
                Ok(r) => r,
                Err(Error::NOT_FOUND) => return Err(Error::READ_ONLY),
                Err(e) => return Err(e),
            }
        } else {
            let (node, made) =
                p.fs.create(cred, &*p.dir, &p.name, vfs::KIND_FILE, excl, mode)?;
            new = made;
            if node.kind() == vfs::KIND_DIR {
                return Err(Error::IS_DIR); // an existing directory (not registered open)
            }
            Resolved {
                node,
                fs: p.fs,
                fs_id: p.fs_id,
            }
        }
    } else {
        resolve_comps_open(cred, comps)?
    };
    let ro = r.fs.read_only();
    let f = File::open(r, comps, flags & vfs::APPEND != 0);
    let dir = f.node().kind() == vfs::KIND_DIR;
    if dir && flags & vfs::CREATE != 0 {
        return Err(Error::IS_DIR);
    }
    if flags & vfs::DIRECTORY != 0 && !dir {
        return Err(Error::NOT_DIR);
    }
    if write {
        if dir {
            return Err(Error::IS_DIR);
        }
        if ro {
            return Err(Error::READ_ONLY);
        }
    }
    // Reading is what one asks for by not asking to write. Who made the file just now needs no
    // leave; anyone else needs it for what was asked, on the very node that was opened.
    let read = flags & vfs::READ != 0 || !write;
    if !new {
        let want = match (read, write) {
            (true, true) => Access::READ | Access::WRITE,
            (true, false) => Access::READ,
            (false, _) => Access::WRITE,
        };
        check(cred, &f.node().perm(), f.node().kind(), want)?;
    }
    if flags & vfs::TRUNC != 0 {
        f.node().truncate(0)?;
    }
    let mut rt = rights::BASIC;
    if read {
        rt |= rights::READ;
    }
    if write {
        rt |= rights::WRITE;
    }
    Ok((f, rt))
}

fn writable(fs: &Arc<dyn FileSystem>) -> KResult<()> {
    if fs.read_only() {
        Err(Error::READ_ONLY)
    } else {
        Ok(())
    }
}

pub fn mkdir(cred: &Cred, path: &str) -> KResult<()> {
    let p = parent(cred, &UserPath::parse(path)?).map_err(|e| {
        if e == Error::BUSY {
            Error::ALREADY_EXISTS
        } else {
            e
        }
    })?;
    writable(&p.fs)?;
    p.fs.create(cred, &*p.dir, &p.name, vfs::KIND_DIR, true, None)?;
    Ok(())
}

pub fn unlink(cred: &Cred, path: &str) -> KResult<()> {
    let p = parent(cred, &UserPath::parse(path)?)?;
    writable(&p.fs)?;
    p.fs.unlink(cred, &*p.dir, &p.name)
}

pub fn rmdir(cred: &Cred, path: &str) -> KResult<()> {
    let p = parent(cred, &UserPath::parse(path)?)?;
    writable(&p.fs)?;
    p.fs.rmdir(cred, &*p.dir, &p.name)
}

pub fn rename(cred: &Cred, from: &str, to: &str) -> KResult<()> {
    // Both paths are checked before either is resolved.
    let (from, to) = (UserPath::parse(from)?, UserPath::parse(to)?);
    let s = parent(cred, &from)?;
    let d = parent(cred, &to)?;
    if s.fs_id != d.fs_id {
        return Err(Error::CROSS_DEVICE);
    }
    writable(&s.fs)?;
    s.fs.rename(cred, &*s.dir, &s.name, &*d.dir, &d.name)
}

/// `FS_CHMOD` / `FS_CHOWN`.
pub fn change(cred: &Cred, path: &str, change: Change) -> KResult<()> {
    let up = UserPath::parse(path)?;
    let comps = up.comps();
    let (fs, _, skip) = mount_for(comps)?;
    writable(&fs)?;
    fs.change(cred, &comps[skip..], change)
}

pub fn stat(cred: &Cred, path: &str) -> KResult<Stat> {
    let up = UserPath::parse(path)?;
    let comps = up.comps();
    let (fs, fs_id, skip) = mount_for(comps)?;
    let mut s = fs.stat_path(cred, &comps[skip..])?;
    s.fs_id = fs_id;
    if fs.read_only() {
        s.flags |= vfs::FLAG_READ_ONLY;
    }
    Ok(s)
}

pub fn statfs(cred: &Cred, path: &str) -> KResult<StatFs> {
    let r = resolve_comps(cred, UserPath::parse(path)?.comps())?;
    let mut s = r.fs.statfs()?;
    s.fs_id = r.fs_id;
    Ok(s)
}

/// Names in a directory (self-tests and diagnostics).
pub fn list(path: &str) -> KResult<Vec<String>> {
    let (f, _) = open(&Cred::ROOT, path, vfs::READ | vfs::DIRECTORY)?;
    let mut out = Vec::new();
    let mut ents = alloc::vec![sora_abi::DirEntry::empty(); 16];
    loop {
        let n = f.readdir(&mut ents)?;
        if n == 0 {
            return Ok(out);
        }
        for e in &ents[..n] {
            out.push(String::from_utf8_lossy(e.name()).into_owned());
        }
    }
}
