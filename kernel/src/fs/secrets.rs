//! The protected secret store: records in [`vfs::SECRETS_DIR`] at the root of the data volume.
//!
//! Path-taking calls never reach it ([`super::UserPath`] refuses every path into it, and
//! listings of the volume's root leave it out); these functions are the only way in, behind
//! the `SECRET_*` syscalls, which require a resource handle with `rights::SECRETS`. Records
//! are opaque bytes (the agent's format lives in `sora_agent::keystore`).
//!
//! Each user has a store of their own: root's records are in that directory, another user's
//! in `.u<uid>` below it (no record name starts with `.`). The user is the calling
//! process's, never something the caller passes, so one person cannot name another's record.
//!
//! A write goes to a temporary file in the store, is renamed over the record and committed
//! before the call returns, so a power cut leaves the old record or the new one. One lock
//! serialises every operation (they are rare). Kernel copies of record bytes are erased
//! ([`SecretBuf`]); the volume's block cache is not (kernel memory, never mapped to users).

use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sora_abi::{fs as vfs, limits};
use sora_crypto::zeroize::Zeroize;
use sora_users::{Cred, Mode};

use super::{FileSystem, Node, OpenNode};
use crate::info;
use crate::object::{Error, KResult};
use crate::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

/// Record bytes in kernel memory, erased (the whole allocation) when dropped.
pub struct SecretBuf(Vec<u8>);

impl SecretBuf {
    /// `len` zero bytes (allocated once: nothing is reallocated, so no copy stays behind).
    pub fn zeroed(len: usize) -> SecretBuf {
        SecretBuf(alloc::vec![0u8; len])
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.0
    }

    fn truncate(&mut self, n: usize) {
        self.0[n..].zeroize();
        self.0.truncate(n);
    }
}

impl Drop for SecretBuf {
    fn drop(&mut self) {
        let cap = self.0.capacity();
        self.0.resize(cap, 0);
        self.0.as_mut_slice().zeroize();
    }
}

fn check_name(name: &str) -> KResult<()> {
    if vfs::valid_secret_name(name.as_bytes()) {
        Ok(())
    } else {
        Err(Error::INVALID)
    }
}

/// The directory of `uid`'s store below [`vfs::SECRETS_DIR`]; root has none of its own.
fn own_dir(uid: u16) -> Option<alloc::string::String> {
    (uid != 0).then(|| format!(".u{uid}"))
}

/// The store directory of `uid` on `fs`, created when `create` (`NOT_FOUND` otherwise).
fn store(fs: &dyn FileSystem, uid: u16, create: bool) -> KResult<Arc<dyn Node>> {
    let all = directory(fs, &*fs.root(), vfs::SECRETS_DIR, create)?;
    match own_dir(uid) {
        Some(name) => directory(fs, &*all, &name, create),
        None => Ok(all),
    }
}

/// The directory `name` in `parent`, created when `create`.
fn directory(
    fs: &dyn FileSystem,
    parent: &dyn Node,
    name: &str,
    create: bool,
) -> KResult<Arc<dyn Node>> {
    let dir = match parent.lookup(name) {
        Ok(d) => d,
        Err(Error::NOT_FOUND) if create => {
            if fs.read_only() {
                return Err(Error::READ_ONLY);
            }
            let mode = Mode::new(0o700);
            fs.create(&Cred::ROOT, parent, name, vfs::KIND_DIR, false, mode)?
                .0
        }
        Err(e) => return Err(e),
    };
    if dir.kind() != vfs::KIND_DIR {
        return Err(Error::NOT_DIR);
    }
    Ok(dir)
}

/// The record `name` of `uid`'s store on `fs`.
pub fn read(fs: &dyn FileSystem, uid: u16, name: &str) -> KResult<SecretBuf> {
    check_name(name)?;
    let _g = LOCK.lock();
    let own = own_dir(uid);
    let mut path: Vec<&str> = alloc::vec![vfs::SECRETS_DIR];
    path.extend(own.as_deref());
    path.push(name);
    let node = OpenNode::from_registered(fs.walk_open(&Cred::ROOT, &path)?);
    if node.kind() != vfs::KIND_FILE {
        return Err(Error::NOT_FOUND);
    }
    let size = node.size() as usize;
    if size > limits::SECRET_MAX {
        return Err(Error::IO);
    }
    let mut buf = SecretBuf::zeroed(size);
    let mut done = 0;
    while done < size {
        let n = node.read_at(done as u64, &mut buf.as_mut_slice()[done..])?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Ok(buf)
}

/// Creates or replaces the record `name` of `uid` with `data` and commits the volume.
pub fn write(fs: &dyn FileSystem, uid: u16, name: &str, data: &[u8]) -> KResult<()> {
    check_name(name)?;
    if data.is_empty() || data.len() > limits::SECRET_MAX {
        return Err(Error::INVALID);
    }
    let _g = LOCK.lock();
    if fs.read_only() {
        return Err(Error::READ_ONLY);
    }
    let dir = store(fs, uid, true)?;
    // `name` never starts with '.', so the temporary file cannot collide with a record.
    let tmp = format!(".tmp-{name}");
    let _ = fs.unlink(&Cred::ROOT, &*dir, &tmp);
    let mode = Mode::new(0o600);
    let (file, _) = fs.create(&Cred::ROOT, &*dir, &tmp, vfs::KIND_FILE, true, mode)?;
    let node = OpenNode::from_registered(file);
    let written = (|| {
        let mut done = 0;
        while done < data.len() {
            let n = node.write_at(done as u64, &data[done..])?;
            if n == 0 {
                return Err(Error::IO);
            }
            done += n;
        }
        Ok(())
    })();
    drop(node);
    let renamed = |()| fs.rename(&Cred::ROOT, &*dir, &tmp, &*dir, name);
    if let Err(e) = written.and_then(renamed) {
        let _ = fs.unlink(&Cred::ROOT, &*dir, &tmp);
        return Err(e);
    }
    fs.sync()
}

/// Removes the record `name` of `uid` and commits the volume.
pub fn remove(fs: &dyn FileSystem, uid: u16, name: &str) -> KResult<()> {
    check_name(name)?;
    let _g = LOCK.lock();
    if fs.read_only() {
        return Err(Error::READ_ONLY);
    }
    let dir = store(fs, uid, false)?;
    // A write that a crash cut between creating the temporary file and renaming it leaves
    // the record's bytes there: they go with the record.
    let tmp_gone = fs
        .unlink(&Cred::ROOT, &*dir, &format!(".tmp-{name}"))
        .is_ok();
    match fs.unlink(&Cred::ROOT, &*dir, name) {
        Err(Error::NOT_FOUND) if tmp_gone => {}
        r => r?,
    }
    fs.sync()
}

/// A line for the console about a change (never the contents; `name` is validated ASCII).
pub fn note(what: &str, name: &str, pid: u64) {
    info!("fs: secret '{}' {} by pid {}", name, what, pid);
}
