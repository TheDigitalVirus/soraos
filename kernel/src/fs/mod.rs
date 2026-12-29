//! Virtual file system: a mount table of [`FileSystem`]s, path resolution, and the [`File`]
//! kernel object (an open node + position).
//!
//! The system image (`-initrd`) is mounted read-only at `/` ([`initrd`]). The first suitable
//! virtio-blk disk is mounted read-write at `/data` ([`disk`]: sora-fs, formatted on first
//! use if blank). The volumes of other systems are mounted read-only below `/disks`
//! ([`foreign`]). Path operations (open with flags, mkdir, unlink, rename, stat, ...) live in
//! [`ops`]; background write-back and `sync` in [`writeback`].
//!
//! Locking: [`File`] positions are sleeping mutexes and disk filesystems use one fair
//! sleeping lock each, so every file operation may block. Nothing here may run in IRQ
//! context; dropping a [`File`] never blocks (disk closes are deferred, see
//! [`Node::close`]).

pub mod console;
pub mod disk;
pub mod fairlock;
pub mod foreign;
pub mod initrd;
pub mod ops;
pub mod secrets;
pub mod writeback;

#[cfg(feature = "selftest")]
mod disk_tests;
#[cfg(feature = "selftest")]
mod tests;

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sora_abi::{DirEntry, Stat, StatFs, fs as vfs, limits, obj};
use sora_users::{Access, Cred, Gid, Kind, Mode, Perm, Uid};

use crate::object::vmo::Vmo;
use crate::object::{Error, KResult, KernelObject, new_koid};
use crate::sync::{Mutex, SpinLock};
use crate::{info, warn};

/// `ACCESS` unless `ok`.
pub fn require(ok: bool) -> KResult<()> {
    if ok { Ok(()) } else { Err(Error::ACCESS) }
}

/// `ACCESS` unless `cred` may do all of `want` with a node of this kind and `perm`.
pub fn check(cred: &Cred, perm: &Perm, kind: u32, want: Access) -> KResult<()> {
    let kind = if kind == vfs::KIND_DIR {
        Kind::Dir
    } else {
        Kind::File
    };
    require(cred.allowed(perm, kind, want))
}

/// Root's, with the nine permissions and sticky bit of `mode`.
pub fn root_perm(mode: u16) -> Perm {
    perm_of(0, 0, mode)
}

/// The owner, group and mode a filesystem holds (other bits of the mode word mean nothing).
pub fn perm_of(uid: u16, gid: u16, mode: u16) -> Perm {
    Perm {
        owner: Uid(uid),
        group: Gid(gid),
        mode: Mode::new(mode & 0o1777).expect("masked"),
    }
}

/// What `FS_CHMOD` and `FS_CHOWN` change.
#[derive(Clone, Copy)]
pub enum Change {
    Mode(Mode),
    Owner(Option<Uid>, Option<Gid>),
}

/// A file, directory or device inside a filesystem.
pub trait Node: Send + Sync {
    /// `sora_abi::fs::KIND_*`.
    fn kind(&self) -> u32;
    /// Bytes; number of entries for a directory.
    fn size(&self) -> u64;
    /// Inode number (unique within the filesystem).
    fn ino(&self) -> u64 {
        0
    }
    /// Whose it is and its mode, as they were when the node was looked up. Without its own,
    /// everybody may read it and nobody but root may change it.
    fn perm(&self) -> Perm {
        root_perm(if self.kind() == vfs::KIND_DIR {
            0o555
        } else {
            0o444
        })
    }
    /// Attributes (`fs_id` and the read-only flag are filled in by the VFS).
    fn stat(&self) -> KResult<Stat> {
        let perm = self.perm();
        Ok(Stat {
            ino: self.ino(),
            size: self.size(),
            kind: self.kind(),
            mode: perm.mode.bits() as u32,
            uid: perm.owner.0 as u32,
            gid: perm.group.0 as u32,
            nlink: 1,
            ..Stat::default()
        })
    }
    /// Child named `name` (one path component). Asks nobody's leave: userspace gets here only
    /// through [`FileSystem`].
    fn lookup(&self, _name: &str) -> KResult<Arc<dyn Node>> {
        Err(Error::NOT_DIR)
    }
    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> KResult<usize> {
        Err(if self.kind() == vfs::KIND_DIR {
            Error::IS_DIR
        } else {
            Error::UNSUPPORTED
        })
    }
    fn write_at(&self, _offset: u64, _buf: &[u8]) -> KResult<usize> {
        Err(Error::READ_ONLY)
    }
    /// Writes at the end of the file atomically; returns the bytes written and the new end.
    fn append(&self, _buf: &[u8]) -> KResult<(usize, u64)> {
        Err(Error::READ_ONLY)
    }
    fn truncate(&self, _size: u64) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    /// `None` leaves a time unchanged. The owner and root only.
    fn set_times(&self, _cred: &Cred, _crtime: Option<u64>, _mtime: Option<u64>) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    /// Fills `out` with directory entries starting at `cookie` (0 = first); returns how many
    /// and the cookie of the next one. 0 entries = end of directory.
    fn readdir(&self, _cookie: u64, _out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        Err(Error::NOT_DIR)
    }
    /// A VMO with the file contents (zero-copy where the filesystem can).
    fn vmo(&self) -> KResult<Arc<Vmo>> {
        Err(if self.kind() == vfs::KIND_DIR {
            Error::IS_DIR
        } else {
            Error::UNSUPPORTED
        })
    }
    /// [`Node::vmo`] is cheap and shares physical pages (programs are mapped from it).
    fn zero_copy(&self) -> bool {
        false
    }
    /// Registers an open of this node (paired with exactly one [`Node::close`]). Prefer
    /// [`FileSystem::walk_open`], which resolves and registers atomically.
    fn open(&self) -> KResult<()> {
        Ok(())
    }
    /// The [`File`] went away. Called from `Drop`: must not block.
    fn close(&self) {}
}

pub trait FileSystem: Send + Sync {
    fn root(&self) -> Arc<dyn Node>;
    fn name(&self) -> &str;
    fn read_only(&self) -> bool;
    /// Resolves `comps` (no `.`/`..`) below the root; every directory on the way must let
    /// `cred` through.
    fn walk(&self, cred: &Cred, comps: &[&str]) -> KResult<Arc<dyn Node>> {
        let mut node = self.root();
        for c in comps {
            if node.kind() == vfs::KIND_DIR {
                check(cred, &node.perm(), node.kind(), Access::EXEC)?;
            }
            node = node.lookup(c)?;
        }
        Ok(node)
    }
    /// Resolves `comps` and registers an open of the result ([`Node::open`]) in one step, so
    /// a concurrent rename or unlink cannot free the node in between. The caller pairs it
    /// with [`Node::close`] (a [`File`] does). What may be done with the node itself is the
    /// caller's to check, by its [`Node::perm`].
    fn walk_open(&self, cred: &Cred, comps: &[&str]) -> KResult<Arc<dyn Node>> {
        let node = self.walk(cred, comps)?;
        node.open()?;
        Ok(node)
    }
    /// Attributes of the node at `comps`, in one step (no race with a rename replacing it).
    fn stat_path(&self, cred: &Cred, comps: &[&str]) -> KResult<Stat> {
        self.walk(cred, comps)?.stat()
    }
    /// Creates `name` in `dir` (`kind`: `KIND_FILE` / `KIND_DIR`). An existing entry is
    /// returned as is unless `excl` (then `ALREADY_EXISTS`). A returned regular file is
    /// registered as open, like [`FileSystem::walk_open`]. A new one is `cred`'s, with `mode`
    /// (without one, 644 or 755); `true` says it is new, and then nothing more is to be asked
    /// about it.
    fn create(
        &self,
        _cred: &Cred,
        _dir: &dyn Node,
        _name: &str,
        _kind: u32,
        _excl: bool,
        _mode: Option<Mode>,
    ) -> KResult<(Arc<dyn Node>, bool)> {
        Err(Error::READ_ONLY)
    }
    fn unlink(&self, _cred: &Cred, _dir: &dyn Node, _name: &str) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    fn rmdir(&self, _cred: &Cred, _dir: &dyn Node, _name: &str) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    fn rename(
        &self,
        _cred: &Cred,
        _sdir: &dyn Node,
        _sname: &str,
        _ddir: &dyn Node,
        _dname: &str,
    ) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    /// Sets the mode, or the owner and group, of what is at `comps`.
    fn change(&self, _cred: &Cred, _comps: &[&str], _change: Change) -> KResult<()> {
        Err(Error::READ_ONLY)
    }
    /// Makes every completed change durable.
    fn sync(&self) -> KResult<()> {
        Ok(())
    }
    /// Usage (`fs_id` is filled in by the VFS).
    fn statfs(&self) -> KResult<StatFs> {
        let mut s = StatFs {
            block_size: 4096,
            flags: if self.read_only() { vfs::FLAG_READ_ONLY } else { 0 },
            ..StatFs::default()
        };
        put_name(&mut s.name, self.name());
        Ok(s)
    }
}

/// Copies a string into a NUL-padded fixed buffer (truncated at a char boundary).
pub fn put_name(out: &mut [u8], s: &str) {
    let mut n = s.len().min(out.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    out[..n].copy_from_slice(&s.as_bytes()[..n]);
    out[n..].fill(0);
}

struct Mount {
    /// Normalised absolute path ("/" or "/data").
    path: String,
    comps: Vec<String>,
    fs: Arc<dyn FileSystem>,
    id: u64,
    /// The volume holds the secret store ([`vfs::SECRETS_DIR`] at its root): paths into it
    /// are refused ([`UserPath`]) and listings of its root leave it out.
    protect: bool,
}

static MOUNTS: SpinLock<Vec<Mount>> = SpinLock::new(Vec::new());

/// Mounts `fs` at `path` (normalised absolute path).
pub fn mount(path: &str, fs: Arc<dyn FileSystem>) -> KResult<()> {
    mount_with(path, fs, false)
}

/// Mounts `fs` at `path`; `protect`: it holds the secret store (the data volume).
pub fn mount_with(path: &str, fs: Arc<dyn FileSystem>, protect: bool) -> KResult<()> {
    let comps = normalize(path)?;
    let mut p = String::from("/");
    p.push_str(&comps.join("/"));
    let comps = comps.iter().map(|c| String::from(*c)).collect();
    let mut m = MOUNTS.lock();
    if m.iter().any(|x| x.path == p) {
        return Err(Error::ALREADY_EXISTS);
    }
    info!(
        "fs: mounted {} at {}{}",
        fs.name(),
        p,
        if protect { " (secret store)" } else { "" }
    );
    m.push(Mount {
        path: p,
        comps,
        fs,
        id: new_koid(),
        protect,
    });
    Ok(())
}

/// Removes the mount at `path` (open files keep their filesystem alive). Self-tests only.
pub fn unmount(path: &str) -> KResult<Arc<dyn FileSystem>> {
    let comps = normalize(path)?;
    let mut m = MOUNTS.lock();
    let i = m
        .iter()
        .position(|x| x.comps.len() == comps.len() && x.comps.iter().zip(&comps).all(|(a, b)| a == b))
        .ok_or(Error::NOT_FOUND)?;
    Ok(m.remove(i).fs)
}

/// Splits an absolute path into components, resolving `.` and `..` lexically. Kernel-internal
/// paths only: a path from userspace goes through [`UserPath::parse`].
pub fn normalize(path: &str) -> KResult<Vec<&str>> {
    if path.len() > limits::PATH_MAX {
        return Err(Error::NAME_TOO_LONG);
    }
    if !path.starts_with('/') {
        return Err(Error::INVALID);
    }
    let mut out: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c if c.len() > limits::NAME_MAX => return Err(Error::NAME_TOO_LONG),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// A path from userspace, normalised, that does not reach the secret store. Every
/// path-taking operation ([`ops`], program loading) takes one, so the refusal cannot be
/// skipped: the check runs on the final components (after `.`, `..` and repeated slashes are
/// resolved lexically; there are no symlinks or hard links, but in the volumes of other
/// systems, and those never lead out of their volume: [`foreign`]) and on the mount that will
/// actually serve the path (longest prefix), before anything is looked up. The answer does not
/// depend on what the store holds: record names and contents are protected. That a store
/// exists (and that it changed) is visible: the root's entry count, its mtime and the
/// volume's usage include it; only listings leave its entry out.
pub struct UserPath<'a> {
    comps: Vec<&'a str>,
}

impl<'a> UserPath<'a> {
    pub fn parse(path: &'a str) -> KResult<UserPath<'a>> {
        let comps = normalize(path)?;
        if in_secret_store(&comps) {
            return Err(Error::ACCESS);
        }
        Ok(UserPath { comps })
    }

    pub fn comps(&self) -> &[&'a str] {
        &self.comps
    }
}

/// Index of the mount covering `comps` (longest prefix) in `m`.
fn covering(m: &[Mount], comps: &[&str]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, mnt) in m.iter().enumerate() {
        if mnt.comps.len() <= comps.len()
            && mnt.comps.iter().zip(comps).all(|(a, b)| a == b)
            && best.is_none_or(|b| mnt.comps.len() > m[b].comps.len())
        {
            best = Some(i);
        }
    }
    best
}

/// Whether `comps` names the secret store of a protected volume or anything below it.
fn in_secret_store(comps: &[&str]) -> bool {
    let m = MOUNTS.lock();
    covering(&m, comps).is_some_and(|i| {
        let mnt = &m[i];
        mnt.protect && comps.get(mnt.comps.len()) == Some(&vfs::SECRETS_DIR)
    })
}

/// The volume holding the secret store (the first protected mount), if any.
pub fn secret_volume() -> Option<Arc<dyn FileSystem>> {
    MOUNTS
        .lock()
        .iter()
        .find(|m| m.protect)
        .map(|m| m.fs.clone())
}

/// A resolved path: the node, its filesystem and the mount's id.
pub struct Resolved {
    pub node: Arc<dyn Node>,
    pub fs: Arc<dyn FileSystem>,
    pub fs_id: u64,
}

/// The mount covering `comps` (longest prefix) and how many components it consumes.
pub(crate) fn mount_for(comps: &[&str]) -> KResult<(Arc<dyn FileSystem>, u64, usize)> {
    if comps.len() > 1 && vfs::DISKS.strip_prefix('/') == Some(comps[0]) {
        foreign::look(); // the volumes there are mounted when somebody first asks for one
    }
    let m = MOUNTS.lock();
    let b = &m[covering(&m, comps).ok_or(Error::NOT_FOUND)?];
    Ok((b.fs.clone(), b.id, b.comps.len()))
}

/// Whether `comps` is exactly the root of a protected volume (its listing hides the store).
fn is_protected_root(comps: &[&str]) -> bool {
    MOUNTS.lock().iter().any(|m| {
        m.protect && m.comps.len() == comps.len() && m.comps.iter().zip(comps).all(|(a, b)| a == b)
    })
}

/// Resolves normalised components.
pub fn resolve_comps(cred: &Cred, comps: &[&str]) -> KResult<Resolved> {
    let (fs, fs_id, skip) = mount_for(comps)?;
    let node = fs.walk(cred, &comps[skip..])?;
    Ok(Resolved { node, fs, fs_id })
}

/// Resolves normalised components and registers an open of the node
/// ([`FileSystem::walk_open`]); hand the result to [`File::open`] or wrap it in [`OpenNode`].
pub fn resolve_comps_open(cred: &Cred, comps: &[&str]) -> KResult<Resolved> {
    let (fs, fs_id, skip) = mount_for(comps)?;
    let node = fs.walk_open(cred, &comps[skip..])?;
    Ok(Resolved { node, fs, fs_id })
}

/// Resolves an absolute path from userspace (refused inside the secret store).
pub fn resolve(cred: &Cred, path: &str) -> KResult<Resolved> {
    resolve_comps(cred, UserPath::parse(path)?.comps())
}

/// A node kept open (registered with its filesystem) for as long as this lives: an unlink
/// or rename-replace meanwhile does not free it. Used to load programs.
pub struct OpenNode(Arc<dyn Node>);

impl OpenNode {
    /// Opens a program from userspace to run it: `x` is what it takes (refused inside the
    /// secret store).
    pub fn new(cred: &Cred, path: &str) -> KResult<OpenNode> {
        let node = OpenNode(resolve_comps_open(cred, UserPath::parse(path)?.comps())?.node);
        check(cred, &node.perm(), node.kind(), Access::EXEC)?;
        Ok(node)
    }

    /// Takes over a node whose open is already registered.
    pub fn from_registered(node: Arc<dyn Node>) -> OpenNode {
        OpenNode(node)
    }
}

impl core::ops::Deref for OpenNode {
    type Target = Arc<dyn Node>;
    fn deref(&self) -> &Arc<dyn Node> {
        &self.0
    }
}

impl Drop for OpenNode {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Resolves an absolute path to a node for the kernel's own use (firmware, settings), as root.
/// Also reports whether its filesystem is read-only.
pub fn lookup(path: &str) -> KResult<(Arc<dyn Node>, bool)> {
    let r = resolve(&Cred::ROOT, path)?;
    let ro = r.fs.read_only();
    Ok((r.node, ro))
}

/// Whether `comps` is exactly a mount point.
fn is_mount_point(comps: &[&str]) -> bool {
    MOUNTS
        .lock()
        .iter()
        .any(|m| m.comps.len() == comps.len() && m.comps.iter().zip(comps).all(|(a, b)| a == b))
}

/// Names of mount points directly below the directory `comps`.
fn child_mounts(comps: &[&str]) -> Vec<String> {
    MOUNTS
        .lock()
        .iter()
        .filter(|m| {
            m.comps.len() == comps.len() + 1 && m.comps.iter().zip(comps).all(|(a, b)| a == b)
        })
        .map(|m| m.comps[comps.len()].clone())
        .collect()
}

/// Every mounted filesystem.
pub fn mounted() -> Vec<(String, Arc<dyn FileSystem>)> {
    MOUNTS
        .lock()
        .iter()
        .map(|m| (m.path.clone(), m.fs.clone()))
        .collect()
}

/// Commits every filesystem (power off, `FS_SYNC`). Returns the first error.
pub fn sync_all() -> KResult<()> {
    let mut r = Ok(());
    for (path, fs) in mounted() {
        if let Err(e) = fs.sync() {
            warn!("fs: sync of {} failed: {:?}", path, e);
            r = r.and(Err(e));
        }
    }
    r
}

struct FileState {
    /// Byte offset, or the readdir cookie of a directory.
    pos: u64,
    /// Directories: the filesystem's own entries are exhausted; `extra` indexes `mounts`.
    fs_done: bool,
    extra: usize,
}

/// An open file or directory.
pub struct File {
    koid: u64,
    node: Arc<dyn Node>,
    fs: Option<Arc<dyn FileSystem>>,
    fs_id: u64,
    append: bool,
    tracked: bool,
    /// Directories: mount points directly below (listed after the directory's entries).
    mounts: Vec<String>,
    /// The root of a protected volume: [`vfs::SECRETS_DIR`] is left out of its listing.
    hide_secrets: bool,
    state: Mutex<FileState>,
}

impl File {
    /// A file object not tied to a mount (no open tracking).
    pub fn new(node: Arc<dyn Node>) -> Arc<Self> {
        Arc::new(Self {
            koid: new_koid(),
            node,
            fs: None,
            fs_id: 0,
            append: false,
            tracked: false,
            mounts: Vec::new(),
            hide_secrets: false,
            state: Mutex::new(FileState {
                pos: 0,
                fs_done: false,
                extra: 0,
            }),
        })
    }

    /// Wraps a resolved node whose open is already registered ([`resolve_comps_open`],
    /// [`FileSystem::create`]); the file's drop closes it.
    pub fn open(r: Resolved, comps: &[&str], append: bool) -> Arc<Self> {
        let dir = r.node.kind() == vfs::KIND_DIR;
        let mounts = if dir { child_mounts(comps) } else { Vec::new() };
        let hide_secrets = dir && is_protected_root(comps);
        Arc::new(Self {
            koid: new_koid(),
            node: r.node,
            fs: Some(r.fs),
            fs_id: r.fs_id,
            append,
            tracked: true,
            mounts,
            hide_secrets,
            state: Mutex::new(FileState {
                pos: 0,
                fs_done: false,
                extra: 0,
            }),
        })
    }

    pub fn node(&self) -> &Arc<dyn Node> {
        &self.node
    }

    pub fn filesystem(&self) -> Option<&Arc<dyn FileSystem>> {
        self.fs.as_ref()
    }

    /// Reads at the current position, advancing it.
    pub fn read(&self, buf: &mut [u8]) -> KResult<usize> {
        let mut st = self.state.lock();
        let n = self.node.read_at(st.pos, buf)?;
        st.pos += n as u64;
        Ok(n)
    }

    pub fn write(&self, buf: &[u8]) -> KResult<usize> {
        let mut st = self.state.lock();
        if self.append {
            let (n, end) = self.node.append(buf)?;
            st.pos = end;
            return Ok(n);
        }
        let n = self.node.write_at(st.pos, buf)?;
        st.pos += n as u64;
        Ok(n)
    }

    pub fn seek(&self, offset: i64, whence: u32) -> KResult<u64> {
        let mut st = self.state.lock();
        let dir = self.node.kind() == vfs::KIND_DIR;
        if dir {
            // A directory position is an opaque cookie: only absolute positions make sense.
            match whence {
                vfs::SEEK_SET => {
                    st.pos = offset as u64;
                    st.fs_done = false;
                    st.extra = 0;
                }
                vfs::SEEK_CUR if offset == 0 => {}
                vfs::SEEK_CUR | vfs::SEEK_END => return Err(Error::INVALID),
                _ => return Err(Error::INVALID),
            }
            return Ok(st.pos);
        }
        let base: i128 = match whence {
            vfs::SEEK_SET => 0,
            vfs::SEEK_CUR => st.pos as i128,
            vfs::SEEK_END => self.node.size() as i128,
            _ => return Err(Error::INVALID),
        };
        let new = base + offset as i128;
        if !(0..=i64::MAX as i128).contains(&new) {
            return Err(Error::INVALID);
        }
        st.pos = new as u64;
        Ok(st.pos)
    }

    /// Reads up to `out.len()` directory entries from the current position.
    pub fn readdir(&self, out: &mut [DirEntry]) -> KResult<usize> {
        let mut st = self.state.lock();
        if out.is_empty() {
            return Ok(0);
        }
        while !st.fs_done {
            let (n, next) = self.node.readdir(st.pos, out)?;
            if n == 0 {
                st.fs_done = true;
                break;
            }
            st.pos = next;
            let n = if self.hide_secrets {
                remove_secret_store(&mut out[..n])
            } else {
                n
            };
            // A batch that held only the store's entry is not the end of the directory.
            if n > 0 {
                return Ok(n);
            }
        }
        let mut n = 0;
        while n < out.len() && st.extra < self.mounts.len() {
            let name = &self.mounts[st.extra];
            st.extra += 1;
            if self.node.lookup(name).is_ok() {
                continue; // the directory has its own entry of that name
            }
            out[n] = dirent(name, vfs::KIND_DIR, vfs::UNCOUNTED, 0, root_perm(0o555));
            n += 1;
        }
        Ok(n)
    }

    /// Attributes with the VFS fields filled in.
    pub fn stat(&self) -> KResult<Stat> {
        let mut s = self.node.stat()?;
        s.fs_id = self.fs_id;
        if self.fs.as_ref().is_some_and(|f| f.read_only()) {
            s.flags |= vfs::FLAG_READ_ONLY;
        }
        Ok(s)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if self.tracked {
            self.node.close();
        }
    }
}

impl KernelObject for File {
    fn obj_type(&self) -> u32 {
        obj::FILE
    }
    fn koid(&self) -> u64 {
        self.koid
    }
}

/// Drops the secret store's entry from `ents` (keeping the order); returns how many remain.
fn remove_secret_store(ents: &mut [DirEntry]) -> usize {
    let mut k = 0;
    for i in 0..ents.len() {
        if ents[i].name() != vfs::SECRETS_DIR.as_bytes() {
            ents[k] = ents[i];
            k += 1;
        }
    }
    k
}

/// Builds a `DirEntry` (names longer than `NAME_MAX` are truncated; filesystems never
/// produce them).
pub fn dirent(name: &str, kind: u32, size: u64, mtime: u64, perm: Perm) -> DirEntry {
    let mut e = DirEntry::empty();
    e.uid = perm.owner.0;
    e.gid = perm.group.0;
    e.mode = u32::from(perm.mode.bits());
    let n = name.len().min(limits::NAME_MAX);
    e.name[..n].copy_from_slice(&name.as_bytes()[..n]);
    e.name_len = n as u32;
    e.kind = kind;
    e.size = size;
    e.mtime = mtime;
    e
}

/// Bytes read at a time when a file is copied into a VMO.
const SNAPSHOT_CHUNK: usize = 256 * 1024;

/// A private copy of the file `node` (see `FILE_GET_VMO`).
fn snapshot(node: &dyn Node) -> KResult<Arc<Vmo>> {
    if node.kind() != vfs::KIND_FILE {
        return Err(Error::IS_DIR);
    }
    let size = node.stat()?.size;
    if size == 0 {
        return Err(Error::INVALID);
    }
    if size > limits::VMO_MAX as u64 {
        return Err(Error::NO_MEMORY);
    }
    let size = size as usize;
    let v = Vmo::new_anon(size)?;
    let mut buf = alloc::vec![0u8; size.min(SNAPSHOT_CHUNK)];
    let mut off = 0;
    while off < size {
        let want = (size - off).min(buf.len());
        let n = node.read_at(off as u64, &mut buf[..want])?;
        if n == 0 {
            break; // truncated meanwhile: the rest stays zero
        }
        v.write(off, &buf[..n])?;
        off += n;
    }
    // Only after its last byte does a damaged file of another system say that it is one.
    node.read_at(off as u64, &mut buf[..1])?;
    Ok(v)
}

/// Mounts the system image at `/`, the data disk at `/data` and the other disks at `/disks`
/// (`LATE_INIT` stage `proc`).
pub fn init() {
    match initrd::InitrdFs::from_boot() {
        Ok(Some(fs)) => {
            let _ = mount("/", fs);
        }
        Ok(None) => warn!("fs: no system image (QEMU -initrd); userspace unavailable"),
        Err(e) => warn!("fs: invalid system image: {}", e),
    }
    console::init();
    disk::mount_data();
    foreign::init();
}
