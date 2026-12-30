//! The persistent filesystem: a [sora-fs](sora_fs) volume on a block device, behind the VFS
//! [`FileSystem`] / [`Node`] traits.
//!
//! # Mount policy (boot, [`mount_data`])
//! `data=<dev>` on the command line picks the device (`data=none`: no data disk); otherwise
//! every block device is considered in discovery order. A device holding a sora-fs volume is
//! mounted (read-only if the device is); a **blank** writable device (both superblock slots
//! all zeros, and no volume of another system known to be there) is formatted first, unless it
//! is a machine's own disk (NVMe, SATA), which is only formatted when `data=` names it;
//! anything else (foreign or damaged data) is logged and left untouched. The first success is
//! mounted at `/data`. No disk: no `/data`, boot goes on.
//!
//! # Locking
//! One [`FairMutex`] per volume around the [`Fs`] (sora-fs has no internal locking and sleeps
//! on device I/O under it). Every VFS call is one short critical section: large reads and
//! writes are split by the syscall layer, so a busy process delays others by at most one
//! chunk. No spinlock is held across I/O and nothing runs in IRQ context. User memory is never
//! touched under the lock (the syscall layer copies through kernel buffers).
//!
//! # Durability
//! Changes are committed by [`super::writeback`] [`SYNC_DELAY_NS`] after the first unsynced
//! change, by `FILE_SYNC` / `FS_SYNC`, and before power off / reboot.
//!
//! # Errors
//! An I/O or corruption error in the middle of a modification makes sora-fs abandon the open
//! transaction ("poisoned"). The volume is then remounted **read-only** at its last commit
//! (uncommitted changes are lost, open files stay readable by inode number), `StatFs::flags`
//! reports `FLAG_ERRORS | FLAG_READ_ONLY`, and modifications fail with `READ_ONLY`. If even
//! that remount fails every call returns `IO`. A reboot mounts it read-write again. The
//! kernel never panics on disk contents.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sora_abi::{DirEntry, Stat, StatFs, fs as vfs, limits};
use sora_fs::{Attr, FormatOptions, Fs, Ino, Kind, MountOptions, Probe, ROOT_INO};
use sora_users::{Access, Cred, Gid, Mode, Perm, Uid};

use super::fairlock::{FairGuard, FairMutex};
use super::{Change, FileSystem, Node, check, dirent, perm_of, put_name, require};
use crate::drivers::block::{self, BlockError};
use crate::object::vmo::Vmo;
use crate::object::{Error, KResult};
use crate::sync::SpinLock;
use crate::time::Instant;
use crate::{bootargs, info, time, warn};

/// Background commit delay after the first unsynced change.
pub const SYNC_DELAY_NS: u64 = 3_000_000_000;
/// Block cache per volume.
const CACHE_BYTES: usize = 8 << 20;

/// A kernel block device as seen by sora-fs.
pub struct KDev(pub Arc<dyn block::BlockDevice>);

fn blk_err(e: BlockError) -> sora_fs::Error {
    match e {
        BlockError::ReadOnly => sora_fs::Error::ReadOnly,
        BlockError::Unsupported => sora_fs::Error::Unsupported,
        _ => sora_fs::Error::Io,
    }
}

impl sora_fs::BlockDevice for KDev {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn num_blocks(&self) -> u64 {
        self.0.num_blocks()
    }
    fn read_only(&self) -> bool {
        self.0.read_only()
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> sora_fs::Result<()> {
        self.0.read_blocks(lba, buf).map_err(blk_err)
    }
    fn write_blocks(&self, lba: u64, buf: &[u8]) -> sora_fs::Result<()> {
        self.0.write_blocks(lba, buf).map_err(blk_err)
    }
    fn flush(&self) -> sora_fs::Result<()> {
        self.0.flush().map_err(blk_err)
    }
}

/// sora-fs error -> syscall error.
pub fn map_err(e: sora_fs::Error) -> Error {
    use sora_fs::Error as E;
    match e {
        E::NotFound => Error::NOT_FOUND,
        E::Exists => Error::ALREADY_EXISTS,
        E::NotDir => Error::NOT_DIR,
        E::IsDir => Error::IS_DIR,
        E::NotEmpty => Error::NOT_EMPTY,
        E::NoSpace => Error::NO_SPACE,
        E::NameTooLong => Error::NAME_TOO_LONG,
        E::InvalidName | E::Invalid => Error::INVALID,
        E::FileTooLarge => Error::OUT_OF_RANGE,
        E::ReadOnly => Error::READ_ONLY,
        E::Unsupported => Error::UNSUPPORTED,
        E::Corrupt | E::Io | E::Poisoned => Error::IO,
    }
}

impl From<sora_fs::Error> for Error {
    fn from(e: sora_fs::Error) -> Error {
        map_err(e)
    }
}

fn perm(s: &sora_fs::Stat) -> Perm {
    perm_of(s.uid, s.gid, s.mode)
}

/// The inode `name` in the directory `dir`, if `cred` may go through that directory.
fn enter(fs: &mut Fs<KDev>, cred: &Cred, dir: Ino, name: &str) -> KResult<Ino> {
    let may = |d: &sora_fs::Stat| check(cred, &perm(d), vfs::KIND_DIR, Access::EXEC).is_ok();
    fs.lookup_if(dir, name, may)?.ok_or(Error::ACCESS)
}

/// The inode `name` of `dir`, if `cred` may take that name away (or give it to another file).
fn removable(fs: &mut Fs<KDev>, cred: &Cred, dir: Ino, name: &str) -> KResult<Ino> {
    let target = enter(fs, cred, dir, name)?;
    let owner = Uid(fs.stat(target)?.uid);
    require(cred.may_remove(&perm(&fs.stat(dir)?), owner))?;
    Ok(target)
}

fn kind_of(k: Kind) -> u32 {
    match k {
        Kind::File => vfs::KIND_FILE,
        Kind::Dir => vfs::KIND_DIR,
    }
}

/// Timestamps: wall clock (ns since the Unix epoch) when there is an RTC, else monotonic.
fn clock_ns() -> u64 {
    crate::drivers::rtc::wall_ns().unwrap_or_else(time::now_ns)
}

fn mount_options(read_only: bool) -> MountOptions {
    MountOptions {
        read_only,
        cache_bytes: CACHE_BYTES,
        clock: Some(Box::new(clock_ns)),
    }
}

/// Counters (diagnostics and benchmarks).
#[derive(Default)]
pub struct DiskStats {
    pub commits: AtomicU64,
    pub last_commit_us: AtomicU64,
    pub background_commits: AtomicU64,
}

struct Inner {
    /// `None` once a failed volume could not even be remounted read-only.
    fs: Option<Fs<KDev>>,
}

/// A mounted sora-fs volume.
pub struct DiskFs {
    me: Weak<DiskFs>,
    label: String,
    inner: FairMutex<Inner>,
    /// Inodes whose last `File` was dropped; closed under the lock by the next operation (or
    /// the write-back thread), because `Drop` must not block.
    closes: SpinLock<Vec<Ino>>,
    /// Monotonic deadline of the next background commit; 0 = clean / not scheduled.
    due: AtomicU64,
    ro: AtomicBool,
    errors: AtomicBool,
    pub stats: DiskStats,
}

impl DiskFs {
    /// Mounts the sora-fs volume on `dev`. `background`: commit in the background and take
    /// part in `sync_all` (the boot mount; self-tests pass `false`).
    pub fn mount(
        dev: Arc<dyn block::BlockDevice>,
        read_only: bool,
        background: bool,
    ) -> Result<Arc<DiskFs>, sora_fs::Error> {
        let label = format!("sorafs {}", dev.name());
        let fs = Fs::mount(KDev(dev), mount_options(read_only))?;
        let ro = fs.is_read_only();
        let d = Arc::new_cyclic(|me| DiskFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(Inner { fs: Some(fs) }),
            closes: SpinLock::new(Vec::new()),
            due: AtomicU64::new(0),
            ro: AtomicBool::new(ro),
            errors: AtomicBool::new(false),
            stats: DiskStats::default(),
        });
        if background {
            super::writeback::register(&d);
        }
        Ok(d)
    }

    /// Formats `dev` (destroying its contents).
    pub fn format(dev: &Arc<dyn block::BlockDevice>) -> Result<(), sora_fs::Error> {
        let mut uuid = [0u8; 8];
        // Not a secret, only unique: without an entropy source the clock alone is enough.
        if crate::random::fill(&mut uuid).is_err() {
            uuid = [0; 8];
        }
        let uuid = u64::from_le_bytes(uuid) ^ time::now_ns();
        sora_fs::format(
            &KDev(dev.clone()),
            &FormatOptions {
                blocks: None,
                uuid,
                time: clock_ns(),
            },
        )
    }

    fn arc(&self) -> Arc<DiskFs> {
        self.me.upgrade().expect("DiskFs alive while used")
    }

    fn node(&self, ino: Ino, kind: u32, perm: Perm) -> Arc<dyn Node> {
        Arc::new(DiskNode {
            fs: self.arc(),
            ino,
            kind,
            perm,
        })
    }

    /// Takes the lock and processes deferred closes.
    fn lock(&self) -> FairGuard<'_, Inner> {
        let mut g = self.inner.lock();
        self.drain_closes(&mut g);
        g
    }

    fn drain_closes(&self, g: &mut Inner) {
        let list = core::mem::take(&mut *self.closes.lock());
        if let Some(fs) = g.fs.as_mut() {
            for ino in list {
                let _ = fs.close(ino);
            }
        }
    }

    /// Runs one filesystem operation under the lock; handles poisoning and schedules the
    /// background commit.
    fn op<R, E: Into<Error>>(&self, f: impl FnOnce(&mut Fs<KDev>) -> Result<R, E>) -> KResult<R> {
        let mut g = self.lock();
        let Some(fs) = g.fs.as_mut() else {
            return Err(Error::IO);
        };
        let r = f(fs);
        self.after(&mut g);
        r.map_err(Into::into)
    }

    /// Like [`op`](Self::op) for modifications: refused up front on a read-only volume.
    fn op_mut<R, E: Into<Error>>(
        &self,
        f: impl FnOnce(&mut Fs<KDev>) -> Result<R, E>,
    ) -> KResult<R> {
        if self.ro.load(Ordering::Acquire) {
            return Err(if self.errors.load(Ordering::Acquire) && self.dead() {
                Error::IO
            } else {
                Error::READ_ONLY
            });
        }
        self.op(f)
    }

    fn dead(&self) -> bool {
        self.inner.lock().fs.is_none()
    }

    fn after(&self, g: &mut Inner) {
        let Some(fs) = g.fs.as_ref() else { return };
        if fs.is_poisoned() {
            self.degrade(g);
        } else if fs.has_unsynced_changes() && self.due.load(Ordering::Acquire) == 0 {
            self.due
                .store(time::now_ns() + SYNC_DELAY_NS, Ordering::Release);
            super::writeback::kick();
        }
    }

    /// The open transaction was abandoned: continue read-only from the last commit.
    fn degrade(&self, g: &mut Inner) {
        let Some(fs) = g.fs.take() else { return };
        self.errors.store(true, Ordering::Release);
        self.ro.store(true, Ordering::Release);
        self.due.store(0, Ordering::Release);
        warn!(
            "fs: {}: I/O or corruption error; changes since the last commit are lost, \
             remounting read-only",
            self.label
        );
        match Fs::mount(fs.into_device(), mount_options(true)) {
            Ok(f) => g.fs = Some(f),
            Err(e) => warn!("fs: {}: read-only remount failed ({}); unusable", self.label, e),
        }
    }

    /// The background commit deadline (0 = none).
    pub fn due(&self) -> u64 {
        self.due.load(Ordering::Acquire)
    }

    pub fn has_pending_closes(&self) -> bool {
        !self.closes.lock().is_empty()
    }

    /// Processes deferred closes now (write-back thread).
    pub fn drain(&self) {
        let mut g = self.lock();
        self.after(&mut g);
    }

    /// Commits now (`background`: the write-back thread's commit).
    pub fn commit(&self, background: bool) -> KResult<()> {
        let mut g = self.lock();
        self.due.store(0, Ordering::Release);
        let Some(fs) = g.fs.as_mut() else {
            return Err(Error::IO);
        };
        if fs.is_read_only() || !fs.has_unsynced_changes() {
            return Ok(());
        }
        let t = Instant::now();
        let r = fs.sync();
        let us = t.elapsed().as_micros() as u64;
        self.stats.commits.fetch_add(1, Ordering::Relaxed);
        self.stats.last_commit_us.store(us, Ordering::Relaxed);
        if background {
            self.stats.background_commits.fetch_add(1, Ordering::Relaxed);
        }
        self.after(&mut g);
        r.map_err(map_err)
    }

    /// Full consistency check (self-tests; reads the whole metadata tree under the lock).
    #[cfg(feature = "selftest")]
    pub fn fsck_clean(&self) -> KResult<bool> {
        self.op(|fs| fs.fsck().map(|r| r.is_clean()))
    }

    /// Whether the open transaction has uncommitted changes.
    pub fn dirty(&self) -> bool {
        self.inner
            .lock()
            .fs
            .as_ref()
            .is_some_and(|f| f.has_unsynced_changes())
    }

    pub fn has_errors(&self) -> bool {
        self.errors.load(Ordering::Acquire)
    }

    fn ino_of(n: &dyn Node) -> Ino {
        n.ino()
    }
}

impl FileSystem for DiskFs {
    fn root(&self) -> Arc<dyn Node> {
        let p = self.op(|fs| fs.stat(ROOT_INO));
        // A volume that cannot be read lets nobody in; the next call says why.
        self.node(
            ROOT_INO,
            vfs::KIND_DIR,
            p.map_or(perm_of(0, 0, 0), |s| perm(&s)),
        )
    }

    fn name(&self) -> &str {
        &self.label
    }

    fn read_only(&self) -> bool {
        self.ro.load(Ordering::Acquire)
    }

    fn walk(&self, cred: &Cred, comps: &[&str]) -> KResult<Arc<dyn Node>> {
        let (ino, st) = self.op(|fs| {
            let ino = lookup_path(fs, cred, comps)?;
            KResult::Ok((ino, fs.stat(ino)?))
        })?;
        Ok(self.node(ino, kind_of(st.kind), perm(&st)))
    }

    /// Lookup and open registration under one lock acquisition.
    fn walk_open(&self, cred: &Cred, comps: &[&str]) -> KResult<Arc<dyn Node>> {
        let (ino, st) = self.op(|fs| {
            let ino = lookup_path(fs, cred, comps)?;
            let st = fs.stat(ino)?;
            if st.kind == Kind::File {
                fs.open(ino)?;
            }
            KResult::Ok((ino, st))
        })?;
        Ok(self.node(ino, kind_of(st.kind), perm(&st)))
    }

    fn stat_path(&self, cred: &Cred, comps: &[&str]) -> KResult<Stat> {
        self.op(|fs| {
            let ino = lookup_path(fs, cred, comps)?;
            KResult::Ok(to_stat(&fs.stat(ino)?))
        })
    }

    fn create(
        &self,
        cred: &Cred,
        dir: &dyn Node,
        name: &str,
        kind: u32,
        excl: bool,
        mode: Option<Mode>,
    ) -> KResult<(Arc<dyn Node>, bool)> {
        let d = Self::ino_of(dir);
        let k = if kind == vfs::KIND_DIR {
            Kind::Dir
        } else {
            Kind::File
        };
        // What is there already, registered open if it is a file (see `FileSystem::create`).
        let existing = |fs: &mut Fs<KDev>| -> KResult<Option<(Ino, sora_fs::Stat)>> {
            match enter(fs, cred, d, name) {
                Ok(_) if excl => Err(Error::ALREADY_EXISTS),
                Ok(i) => {
                    let st = fs.stat(i)?;
                    if st.kind == Kind::File {
                        fs.open(i)?;
                    }
                    Ok(Some((i, st)))
                }
                Err(Error::NOT_FOUND) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let (ino, st, new) = if self.read_only() {
            // Opening an existing file with CREATE is still fine on a read-only volume.
            let (i, st) = self.op(existing)?.ok_or(Error::READ_ONLY)?;
            (i, st, false)
        } else {
            self.op_mut(|fs| {
                if let Some((i, st)) = existing(fs)? {
                    return Ok((i, st, false));
                }
                require(cred.may_create(&perm(&fs.stat(d)?)))?;
                let default = if k == Kind::Dir { 0o755 } else { 0o644 };
                let attr = Attr {
                    mode: mode.map_or(default, Mode::bits),
                    uid: cred.uid().0,
                    gid: cred.gid().0,
                };
                let i = fs.create_as(d, name, k, attr)?;
                if k == Kind::File {
                    fs.open(i)?;
                }
                KResult::Ok((i, fs.stat(i)?, true))
            })?
        };
        Ok((self.node(ino, kind_of(st.kind), perm(&st)), new))
    }

    fn unlink(&self, cred: &Cred, dir: &dyn Node, name: &str) -> KResult<()> {
        let d = Self::ino_of(dir);
        self.op_mut(|fs| {
            removable(fs, cred, d, name)?;
            KResult::Ok(fs.unlink(d, name)?)
        })
    }

    fn rmdir(&self, cred: &Cred, dir: &dyn Node, name: &str) -> KResult<()> {
        let d = Self::ino_of(dir);
        self.op_mut(|fs| {
            removable(fs, cred, d, name)?;
            KResult::Ok(fs.rmdir(d, name)?)
        })
    }

    fn rename(
        &self,
        cred: &Cred,
        sdir: &dyn Node,
        sname: &str,
        ddir: &dyn Node,
        dname: &str,
    ) -> KResult<()> {
        let (s, d) = (Self::ino_of(sdir), Self::ino_of(ddir));
        self.op_mut(|fs| {
            removable(fs, cred, s, sname)?;
            match removable(fs, cred, d, dname) {
                Ok(_) => {}
                Err(Error::NOT_FOUND) => require(cred.may_create(&perm(&fs.stat(d)?)))?,
                Err(e) => return Err(e),
            }
            KResult::Ok(fs.rename(s, sname, d, dname)?)
        })
    }

    fn change(&self, cred: &Cred, comps: &[&str], change: Change) -> KResult<()> {
        self.op_mut(|fs| {
            let ino = lookup_path(fs, cred, comps)?;
            let st = fs.stat(ino)?;
            match change {
                Change::Mode(mode) => {
                    require(cred.may_chmod(Uid(st.uid)))?;
                    fs.set_mode(ino, mode.bits())?;
                }
                Change::Owner(uid, gid) => {
                    let uid = uid.unwrap_or(Uid(st.uid));
                    let gid = gid.unwrap_or(Gid(st.gid));
                    require(cred.may_chown(&perm(&st), uid, gid))?;
                    fs.set_owner(ino, uid.0, gid.0)?;
                }
            }
            KResult::Ok(())
        })
    }

    fn sync(&self) -> KResult<()> {
        self.commit(false)
    }

    fn statfs(&self) -> KResult<StatFs> {
        let st = self.op(|fs| sora_fs::Result::Ok(fs.statfs()))?;
        let mut flags = 0;
        if self.read_only() {
            flags |= vfs::FLAG_READ_ONLY;
        }
        if self.has_errors() {
            flags |= vfs::FLAG_ERRORS;
        }
        let mut s = StatFs {
            block_size: st.block_size,
            flags,
            total_blocks: st.total_blocks,
            free_blocks: st.free_blocks,
            avail_blocks: st.avail_blocks,
            fs_id: 0,
            name: [0; 32],
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}

fn lookup_path(fs: &mut Fs<KDev>, cred: &Cred, comps: &[&str]) -> KResult<Ino> {
    let mut ino = ROOT_INO;
    for c in comps {
        ino = enter(fs, cred, ino, c)?;
    }
    Ok(ino)
}

/// A file or directory of a [`DiskFs`], by inode number (inode numbers are never reused, so a
/// node of a deleted file just reports `NOT_FOUND`).
pub struct DiskNode {
    fs: Arc<DiskFs>,
    ino: Ino,
    kind: u32,
    perm: Perm,
}

impl DiskNode {
    fn is_file(&self) -> bool {
        self.kind == vfs::KIND_FILE
    }
}

fn to_stat(s: &sora_fs::Stat) -> Stat {
    let dir = s.kind == Kind::Dir;
    Stat {
        ino: s.ino,
        size: if dir { s.entries } else { s.size },
        alloc_bytes: s.blocks * sora_fs::BLOCK_SIZE as u64,
        crtime: s.crtime,
        mtime: s.mtime,
        kind: kind_of(s.kind),
        mode: perm(s).mode.bits() as u32,
        nlink: s.nlink,
        flags: 0,
        fs_id: 0,
        uid: s.uid as u32,
        gid: s.gid as u32,
    }
}

impl Node for DiskNode {
    fn kind(&self) -> u32 {
        self.kind
    }

    fn size(&self) -> u64 {
        self.stat().map_or(0, |s| s.size)
    }

    fn ino(&self) -> u64 {
        self.ino
    }

    fn perm(&self) -> Perm {
        self.perm
    }

    fn stat(&self) -> KResult<Stat> {
        let ino = self.ino;
        self.fs.op(|fs| fs.stat(ino)).map(|s| to_stat(&s))
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Node>> {
        if self.kind != vfs::KIND_DIR {
            return Err(Error::NOT_DIR);
        }
        let d = self.ino;
        let (ino, st) = self.fs.op(|fs| {
            let i = fs.lookup(d, name)?;
            KResult::Ok((i, fs.stat(i)?))
        })?;
        Ok(self.fs.node(ino, kind_of(st.kind), perm(&st)))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        let ino = self.ino;
        self.fs.op(|fs| fs.read_at(ino, offset, buf))
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        let ino = self.ino;
        self.fs.op_mut(|fs| fs.write_at(ino, offset, buf))
    }

    fn append(&self, buf: &[u8]) -> KResult<(usize, u64)> {
        let ino = self.ino;
        self.fs.op_mut(|fs| {
            let end = fs.stat(ino)?.size;
            let n = fs.write_at(ino, end, buf)?;
            sora_fs::Result::Ok((n, end + n as u64))
        })
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        let ino = self.ino;
        self.fs.op_mut(|fs| fs.truncate(ino, size))
    }

    fn set_times(&self, cred: &Cred, crtime: Option<u64>, mtime: Option<u64>) -> KResult<()> {
        let ino = self.ino;
        self.fs.op_mut(|fs| {
            require(cred.may_chmod(Uid(fs.stat(ino)?.uid)))?;
            KResult::Ok(fs.set_times(ino, crtime, mtime)?)
        })
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        let d = self.ino;
        self.fs.op(|fs| {
            let mut c = cookie;
            let mut n = 0;
            while n < out.len() {
                let Some((e, next)) = fs.readdir(d, c)? else {
                    break;
                };
                // The entry may vanish between `readdir` and `stat` only through corruption.
                let st = fs.stat(e.ino)?;
                let size = if st.kind == Kind::Dir {
                    st.entries
                } else {
                    st.size
                };
                debug_assert!(e.name().len() <= limits::NAME_MAX);
                out[n] = dirent(e.name(), kind_of(e.kind), size, st.mtime, perm(&st));
                n += 1;
                c = next;
            }
            sora_fs::Result::Ok((n, c))
        })
    }

    fn vmo(&self) -> KResult<Arc<Vmo>> {
        super::snapshot(self)
    }

    fn open(&self) -> KResult<()> {
        if !self.is_file() {
            return Ok(());
        }
        let ino = self.ino;
        self.fs.op(|fs| fs.open(ino))
    }

    fn close(&self) {
        if !self.is_file() {
            return;
        }
        self.fs.closes.lock().push(self.ino);
        super::writeback::kick();
    }
}

/// Whether block device `name` holds a sora-fs volume.
pub fn is_volume(name: &str) -> bool {
    block::find(name).is_some_and(|d| matches!(sora_fs::probe(&KDev(d)), Ok(Probe::SoraFs)))
}

/// Boot: finds the data disk and mounts it at `/data` (see the module docs).
pub fn mount_data() {
    let want = bootargs::value("data");
    if want == Some("none") {
        info!("fs: data=none, no data disk");
        return;
    }
    let devs: Vec<_> = match want {
        Some(name) => match block::find(name) {
            Some(d) => vec![d],
            None => {
                warn!("fs: data={}: no such block device", name);
                return;
            }
        },
        None => block::devices(),
    };
    if devs.is_empty() {
        info!("fs: no block device, no /data");
        return;
    }
    for dev in devs {
        let t = Instant::now();
        let name = String::from(dev.name());
        let probe = sora_fs::probe(&KDev(dev.clone()));
        if matches!(probe, Ok(Probe::Blank))
            && let Some(what) = super::foreign::known(&dev)
        {
            info!("fs: {}: holds {}, left untouched", name, what);
            continue;
        }
        let fresh = match probe {
            Ok(Probe::SoraFs) => false,
            Ok(Probe::Blank) if !dev.read_only() && (dev.may_format() || want.is_some()) => {
                if let Err(e) = DiskFs::format(&dev) {
                    warn!("fs: {}: format failed: {}", name, e);
                    continue;
                }
                true
            }
            Ok(Probe::Blank) if !dev.read_only() => {
                info!(
                    "fs: {}: blank, left untouched (data={} on the command line formats it)",
                    name, name
                );
                continue;
            }
            Ok(Probe::Blank) => {
                info!("fs: {}: blank and read-only, skipped", name);
                continue;
            }
            Ok(Probe::Other) => {
                info!("fs: {}: not a sora-fs volume, left untouched", name);
                continue;
            }
            Err(e) => {
                warn!("fs: {}: probe failed: {}", name, e);
                continue;
            }
        };
        let fs = match DiskFs::mount(dev.clone(), dev.read_only(), true) {
            Ok(f) => f,
            Err(e) => {
                warn!("fs: {}: sora-fs volume does not mount ({}), left untouched", name, e);
                continue;
            }
        };
        let st = fs.statfs().unwrap_or_default();
        if super::mount_with("/data", fs.clone(), true).is_err() {
            return;
        }
        info!(
            "fs: /data: {} MiB on {}{}{}, {} MiB free, mounted in {} us",
            (st.total_blocks * 4096) >> 20,
            name,
            if fresh { " (formatted)" } else { "" },
            if fs.read_only() { " read-only" } else { "" },
            (st.avail_blocks * 4096) >> 20,
            t.elapsed().as_micros()
        );
        return;
    }
    info!("fs: no usable data disk, no /data");
}
