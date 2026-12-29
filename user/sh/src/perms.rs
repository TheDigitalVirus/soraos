//! Whose a file is and what may be done with it: `chmod`, `chown`, `chgrp`, `id`.
//!
//! There are no accounts yet, so only two names are known: `root` (user and group 0) and the
//! group `admin`. Everybody else is a number.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_rt::fs::{self, path};
use sora_rt::process;
use sora_users::{Access, ChmodError, Cred, Gid, Kind, Mode, Perm, Uid};

use sora_rt::Error;

use crate::Shell;
use crate::files::msg;

pub fn user_name(uid: u32) -> String {
    match uid {
        0 => String::from("root"),
        n => format!("{n}"),
    }
}

pub fn group_name(gid: u32) -> String {
    match gid {
        0 => String::from("root"),
        g if g == u32::from(Gid::ADMIN.0) => String::from("admin"),
        n => format!("{n}"),
    }
}

/// A number below `u16::MAX` (which is nobody).
fn id_number(text: &str) -> Option<u32> {
    text.parse::<u16>()
        .ok()
        .filter(|n| *n != u16::MAX)
        .map(u32::from)
}

fn user_id(name: &str) -> Option<u32> {
    match name {
        "root" => Some(0),
        n => id_number(n),
    }
}

fn group_id(name: &str) -> Option<u32> {
    match name {
        "root" => Some(0),
        "admin" => Some(u32::from(Gid::ADMIN.0)),
        n => id_number(n),
    }
}

/// Whether this process may `want` of the file at `path` (what `test -r`, `-w` and `-x` say:
/// the mode's answer; the kernel decides again when the file is used).
pub fn allowed(m: &fs::Metadata, want: Access) -> bool {
    let Ok(who) = process::whoami() else {
        return false;
    };
    let count = usize::from(who.count).min(who.groups.len());
    let groups: Vec<Gid> = who.groups[..count].iter().map(|g| Gid(*g)).collect();
    let (Some(cred), Some(mode)) = (
        Cred::new(Uid(who.uid), Gid(who.gid), &groups, who.session),
        Mode::new(m.mode as u16),
    ) else {
        return false;
    };
    let perm = Perm {
        owner: Uid(m.uid as u16),
        group: Gid(m.gid as u16),
        mode,
    };
    let kind = if m.is_dir() { Kind::Dir } else { Kind::File };
    !(want == Access::WRITE && m.read_only()) && cred.allowed(&perm, kind, want)
}

/// What a change does to one file: what `-v` says of it, or why it could not be done.
type Change<'a> = dyn FnMut(&str, &fs::Metadata) -> Result<String, String> + 'a;

impl Shell {
    /// Applies `change` to `full` and, with `-R`, to everything below it (never through a
    /// link). A folder is changed after what is in it, so taking `x` or `r` away does not
    /// shut the walk out.
    fn each(
        &mut self,
        cmd: &str,
        shown: &str,
        full: &str,
        recurse: bool,
        verbose: bool,
        change: &mut Change,
    ) {
        let m = match fs::metadata(full) {
            Ok(m) => m,
            Err(e) => return err!(self, "{}: {}: {}\n", cmd, shown, msg(e)),
        };
        if recurse && m.is_dir() {
            // Listed first: a folder that only the change opens is changed, then gone into.
            let mut list = fs::read_dir(full);
            let first = matches!(list, Err(Error::ACCESS));
            if first {
                self.change_one(cmd, shown, full, &m, verbose, change);
                list = fs::read_dir(full);
            }
            match list {
                Ok(entries) => {
                    for e in entries {
                        match e {
                            Ok(e) if e.is_link() => {}
                            Ok(e) => self.each(
                                cmd,
                                &path::join(shown, &e.name),
                                &path::join(full, &e.name),
                                recurse,
                                verbose,
                                change,
                            ),
                            Err(e) => err!(self, "{}: {}: {}\n", cmd, shown, msg(e)),
                        }
                    }
                }
                Err(e) => err!(self, "{}: {}: {}\n", cmd, shown, msg(e)),
            }
            if first {
                return;
            }
        }
        self.change_one(cmd, shown, full, &m, verbose, change);
    }

    fn change_one(
        &mut self,
        cmd: &str,
        shown: &str,
        full: &str,
        m: &fs::Metadata,
        verbose: bool,
        change: &mut Change,
    ) {
        match change(full, m) {
            Ok(did) if verbose => out!(self, "{}: {}\n", did, shown),
            Ok(_) => {}
            Err(why) => err!(self, "{}: {}: {}\n", cmd, shown, why),
        }
    }

    /// `chmod [-R] [-v] MODE FILE...`.
    pub fn chmod(&mut self, args: &[&str]) {
        // `-x` and `-rw` are modes, not options.
        let mut rest = args;
        let (mut recurse, mut verbose) = (false, false);
        while let Some(a) = rest.first() {
            match a.strip_prefix('-') {
                Some(f) if !f.is_empty() && f.chars().all(|c| c == 'R' || c == 'v') => {
                    recurse |= f.contains('R');
                    verbose |= f.contains('v');
                    rest = &rest[1..];
                }
                _ => break,
            }
        }
        if rest.first() == Some(&"--") {
            rest = &rest[1..];
        }
        let Some((spec, files)) = rest.split_first().filter(|(_, f)| !f.is_empty()) else {
            return err!(self, "usage: chmod [-R] [-v] <mode> <file>...\n");
        };
        // A mode that cannot be read is said once, before any file is touched.
        let why = |e: ChmodError| match e {
            ChmodError::SetId => format!(
                "{spec}: SORAOS has no set-user-ID or set-group-ID (a program runs as who starts it)"
            ),
            ChmodError::Invalid => format!("{spec}: not a mode"),
        };
        let nothing = Mode::new(0).expect("no bits");
        if let Err(e) = sora_users::chmod(spec, nothing, false) {
            return err!(self, "chmod: {}\n", why(e));
        }
        let mut change = |full: &str, m: &fs::Metadata| {
            let old = Mode::new(m.mode as u16 & 0o1777).expect("masked");
            let new = sora_users::chmod(spec, old, m.is_dir()).map_err(why)?;
            fs::chmod(full, u32::from(new.bits())).map_err(|e| String::from(msg(e)))?;
            Ok(format!("mode {:04o} ({new})", new.bits()))
        };
        for f in files {
            let full = self.abs(f);
            self.each("chmod", f, &full, recurse, verbose, &mut change);
        }
    }

    /// `chown [-R] [-v] USER[:GROUP] FILE...`, and `chgrp [-R] [-v] GROUP FILE...`.
    pub fn chown(&mut self, cmd: &str, args: &[&str]) {
        let (flags, ops) = crate::files::flags(args);
        let recurse = flags.contains(&'R');
        let verbose = flags.contains(&'v');
        let group_only = cmd == "chgrp";
        let Some((who, files)) = ops.split_first().filter(|(_, f)| !f.is_empty()) else {
            let what = if group_only { "group" } else { "user[:group]" };
            return err!(self, "usage: {} [-R] [-v] <{}> <file>...\n", cmd, what);
        };
        let (user, group) = if group_only {
            (None, Some(*who))
        } else {
            match who.split_once(':') {
                Some((u, g)) => (Some(u).filter(|u| !u.is_empty()), Some(g)),
                None => (Some(*who), None),
            }
        };
        let uid = match user.map(|u| (u, user_id(u))) {
            Some((u, None)) => return err!(self, "{}: {}: no such user\n", cmd, u),
            u => u.and_then(|(_, id)| id),
        };
        let gid = match group.map(|g| (g, group_id(g))) {
            Some((g, None)) => return err!(self, "{}: {}: no such group\n", cmd, g),
            g => g.and_then(|(_, id)| id),
        };
        let mut change = |full: &str, m: &fs::Metadata| {
            fs::chown(full, uid, gid).map_err(|e| String::from(msg(e)))?;
            Ok(format!(
                "owner {}:{}",
                user_name(uid.unwrap_or(m.uid)),
                group_name(gid.unwrap_or(m.gid))
            ))
        };
        for f in files {
            let full = self.abs(f);
            self.each(cmd, f, &full, recurse, verbose, &mut change);
        }
    }

    /// `id`: who this shell is.
    pub fn id(&mut self, args: &[&str]) {
        if !args.is_empty() {
            return err!(self, "usage: id\n");
        }
        let who = match process::whoami() {
            Ok(w) => w,
            Err(e) => return err!(self, "id: {}\n", msg(e)),
        };
        let named = |id: u16, name: String| {
            if name.parse::<u16>().is_ok() {
                format!("{id}")
            } else {
                format!("{id}({name})")
            }
        };
        let mut line = format!(
            "uid={} gid={}",
            named(who.uid, user_name(who.uid.into())),
            named(who.gid, group_name(who.gid.into()))
        );
        let count = usize::from(who.count).min(who.groups.len());
        for (i, g) in who.groups[..count].iter().enumerate() {
            line += if i == 0 { " groups=" } else { "," };
            line += &named(*g, group_name((*g).into()));
        }
        out!(self, "{}\n", line);
    }
}
