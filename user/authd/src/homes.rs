//! A folder for each person, and what was in `/data/home` before there were accounts: it
//! goes to the first one.
//!
//! A power cut can stop this at any point. The first account's name is written down before
//! anything moves and taken back when everything has; [`finish`] does what is left. Each file
//! moves by one rename, and none ever replaces another.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_rt::error::Error;
use sora_rt::fs;
use sora_users::accounts::{Accounts, FIRST_UID, User};

/// In the folder of the account files: whose the old files are becoming.
const NOTE: &str = "moving";

fn failed(path: &str) -> impl Fn(Error) -> String + '_ {
    move |e| format!("{path}: {e}")
}

/// Writes down that the old files go to `user`, if it is the first account there is. Call it
/// before the account is saved.
pub fn note(dir: &str, user: &str, accounts: &Accounts) -> Result<(), String> {
    let first = accounts.user(user).is_some_and(|u| u.uid.0 == FIRST_UID);
    if !first {
        return Ok(());
    }
    let path = format!("{dir}/{NOTE}");
    fs::write_atomic(&path, user).map_err(failed(&path))
}

/// Gives every account its folder below `data`, and moves what a note says is still to move.
/// Running it again changes nothing.
pub fn finish(dir: &str, data: &str) -> Result<(), String> {
    let accounts = crate::accounts(dir)?;
    let home = format!("{data}/home");
    let tmp = format!("{data}/tmp");
    for (path, mode) in [(&home, 0o755), (&tmp, 0o1777)] {
        fs::create_dir_all(path).map_err(failed(path))?;
        fs::chmod(path, mode).map_err(failed(path))?;
    }
    for user in accounts.users() {
        let path = format!("{home}/{}", user.name);
        folder(&path, user)?;
    }
    let note = format!("{dir}/{NOTE}");
    let name = match fs::read_to_string(&note) {
        Ok(n) => n,
        Err(Error::NOT_FOUND) => return Ok(()),
        Err(e) => return Err(failed(&note)(e)),
    };
    if let Some(user) = accounts.user(&name) {
        let mine = format!("{home}/{name}");
        for entry in names(&home)? {
            if accounts.user(&entry).is_none() {
                take(&format!("{home}/{entry}"), &mine, &entry)?;
            }
        }
        // The folder is closed to others only once all of it is there.
        walk(&mine, &mut |path, is_dir| {
            let like = fs::metadata(path)?;
            if is_dir || like.uid != u32::from(user.uid.0) {
                fs::chown(
                    path,
                    Some(u32::from(user.uid.0)),
                    Some(u32::from(user.gid.0)),
                )?;
            }
            Ok(())
        })?;
        // Running a file takes `x` since there are permissions: what ran before still does.
        walk(data, &mut |path, is_dir| {
            if !is_dir && runs(path)? {
                let mode = fs::metadata(path)?.mode;
                fs::chmod(path, mode | (mode & 0o444) >> 2)?;
            }
            Ok(())
        })?;
    }
    fs::sync().map_err(failed(data))?;
    fs::remove_file(&note).map_err(failed(&note))?;
    fs::sync().map_err(failed(data))
}

/// The folder of `user`, theirs alone. A file in its place is put aside.
fn folder(path: &str, user: &User) -> Result<(), String> {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            let aside = free(path)?;
            fs::rename(path, &aside).map_err(failed(path))?;
            fs::create_dir(path).map_err(failed(path))?;
        }
        Err(Error::NOT_FOUND) => fs::create_dir(path).map_err(failed(path))?,
        Err(e) => return Err(failed(path)(e)),
    }
    let (uid, gid) = (u32::from(user.uid.0), u32::from(user.gid.0));
    fs::chown(path, Some(uid), Some(gid)).map_err(failed(path))?;
    fs::chmod(path, 0o700).map_err(failed(path))
}

fn names(path: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(path).map_err(failed(path))? {
        out.push(entry.map_err(failed(path))?.name);
    }
    Ok(out)
}

/// `path`, or the first of `path.1`, `path.2`... that nothing has.
fn free(path: &str) -> Result<String, String> {
    let mut candidate = path.to_string();
    for n in 1.. {
        match fs::metadata(&candidate) {
            Err(Error::NOT_FOUND) => break,
            Ok(_) => candidate = format!("{path}.{n}"),
            Err(e) => return Err(failed(&candidate)(e)),
        }
    }
    Ok(candidate)
}

fn take(from: &str, to_dir: &str, name: &str) -> Result<(), String> {
    let to = free(&format!("{to_dir}/{name}"))?;
    fs::rename(from, &to).map_err(failed(from))
}

/// `each` on `root` and everything below it.
fn walk(
    root: &str,
    each: &mut dyn FnMut(&str, bool) -> sora_rt::error::Result<()>,
) -> Result<(), String> {
    let mut to_do = alloc::vec![(root.to_string(), true)];
    while let Some((path, is_dir)) = to_do.pop() {
        each(&path, is_dir).map_err(failed(&path))?;
        if !is_dir {
            continue;
        }
        for entry in fs::read_dir(&path).map_err(failed(&path))? {
            let entry = entry.map_err(failed(&path))?;
            to_do.push((format!("{path}/{}", entry.name), entry.is_dir()));
        }
    }
    Ok(())
}

/// A script or a program, by how it starts.
fn runs(path: &str) -> sora_rt::error::Result<bool> {
    let mut start = [0; 4];
    let n = fs::File::open(path)?.read(&mut start)?;
    let start = start.get(..n).unwrap_or_default();
    Ok(start.starts_with(b"#!") || start == b"\x7fELF")
}
