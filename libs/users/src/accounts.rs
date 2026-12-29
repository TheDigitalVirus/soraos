//! The accounts, as `/data/etc` keeps them in text.
//!
//! * `users`: a first line `next:N` (the next number: none is ever given again), then
//!   `name:uid:gid:full name` for each person.
//! * `groups`: `name:gid:member,member`; each person has a group of their own.
//! * `shadow`, which only root reads: `name:$argon2id$...`.
//!
//! Text that cannot be read whole is refused, never read in part: what was left out would be
//! lost at the next write.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::password::PasswordHash;
use crate::{Cred, Gid, Uid};

/// The first number given to a person; below are the system's.
pub const FIRST_UID: u16 = 1000;
/// The group of those who may use `sudo`.
const ADMIN: &str = "admin";
const NAME_MAX: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccountsError {
    /// A name (or full name) that cannot be.
    Name,
    /// There is one of that name already.
    Taken,
    NoUser,
    /// It would leave no one who may administer.
    LastAdmin,
    /// No numbers are left.
    Full,
    /// This line (from 1) cannot be read.
    Line(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct User {
    pub name: String,
    pub uid: Uid,
    pub gid: Gid,
    pub full: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Group {
    name: String,
    gid: Gid,
    members: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Accounts {
    users: Vec<User>,
    groups: Vec<Group>,
    next: u16,
}

impl Default for Accounts {
    fn default() -> Accounts {
        Accounts::new()
    }
}

/// A name a person may have: `[a-z][a-z0-9_-]*`, at most 32, and not one the system uses.
pub fn name_ok(name: &str) -> bool {
    name.len() <= NAME_MAX
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !["root", ADMIN, "next"].contains(&name)
}

fn full_ok(full: &str) -> bool {
    full.len() <= 128 && !full.chars().any(|c| c == ':' || c.is_control())
}

impl Accounts {
    /// No one yet.
    pub fn new() -> Accounts {
        Accounts {
            users: Vec::new(),
            groups: alloc::vec![Group {
                name: ADMIN.into(),
                gid: Gid::ADMIN,
                members: Vec::new(),
            }],
            next: FIRST_UID,
        }
    }

    /// Reads the two files. The line of an error is of the file it is in, `users` first.
    pub fn parse(users: &str, groups: &str) -> Result<Accounts, AccountsError> {
        let mut a = Accounts {
            users: Vec::new(),
            groups: Vec::new(),
            next: 0,
        };
        let mut lines = users.lines();
        a.next = lines
            .next()
            .and_then(|l| l.strip_prefix("next:"))
            .and_then(|n| n.parse().ok())
            .filter(|n| *n >= FIRST_UID)
            .ok_or(AccountsError::Line(1))?;
        for (i, line) in lines.enumerate() {
            let user = a.read_user(line).ok_or(AccountsError::Line(i + 2))?;
            a.users.push(user);
        }
        for (i, line) in groups.lines().enumerate() {
            let group = a.read_group(line).ok_or(AccountsError::Line(i + 1))?;
            a.groups.push(group);
        }
        if a.group_index(ADMIN).is_none() {
            a.groups.insert(0, Accounts::new().groups.remove(0));
        }
        Ok(a)
    }

    fn read_user(&self, line: &str) -> Option<User> {
        let mut f = line.split(':');
        let (name, uid, gid, full) = (f.next()?, f.next()?, f.next()?, f.next()?);
        let (uid, gid): (u16, u16) = (uid.parse().ok()?, gid.parse().ok()?);
        let ok = f.next().is_none()
            && name_ok(name)
            && full_ok(full)
            && (FIRST_UID..self.next).contains(&uid)
            && gid == uid
            && self
                .users
                .iter()
                .all(|u| u.name != name && u.uid != Uid(uid));
        ok.then(|| User {
            name: name.into(),
            uid: Uid(uid),
            gid: Gid(gid),
            full: full.into(),
        })
    }

    fn read_group(&self, line: &str) -> Option<Group> {
        let mut f = line.split(':');
        let (name, gid, members) = (f.next()?, f.next()?, f.next()?);
        let gid = Gid(gid.parse().ok()?);
        let ok = f.next().is_none()
            && (name == ADMIN) == (gid == Gid::ADMIN)
            && (name == ADMIN || name_ok(name))
            && self.groups.iter().all(|g| g.name != name && g.gid != gid);
        ok.then(|| Group {
            name: name.into(),
            gid,
            members: members
                .split(',')
                .filter(|m| !m.is_empty())
                .map(String::from)
                .collect(),
        })
    }

    pub fn users_text(&self) -> String {
        let mut out = String::new();
        // (Writing to a `String` cannot fail.)
        let _ = writeln!(out, "next:{}", self.next);
        for u in &self.users {
            let _ = writeln!(out, "{}:{}:{}:{}", u.name, u.uid.0, u.gid.0, u.full);
        }
        out
    }

    pub fn groups_text(&self) -> String {
        let mut out = String::new();
        for g in &self.groups {
            let _ = writeln!(out, "{}:{}:{}", g.name, g.gid.0, g.members.join(","));
        }
        out
    }

    pub fn users(&self) -> &[User] {
        &self.users
    }

    pub fn user(&self, name: &str) -> Option<&User> {
        self.users.iter().find(|u| u.name == name)
    }

    fn group_index(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|g| g.name == name)
    }

    pub fn user_name(&self, uid: Uid) -> Option<&str> {
        if uid == Uid::ROOT {
            return Some("root");
        }
        self.users
            .iter()
            .find(|u| u.uid == uid)
            .map(|u| u.name.as_str())
    }

    pub fn group_name(&self, gid: Gid) -> Option<&str> {
        if gid == Gid::ROOT {
            return Some("root");
        }
        self.groups
            .iter()
            .find(|g| g.gid == gid)
            .map(|g| g.name.as_str())
    }

    pub fn is_admin(&self, name: &str) -> bool {
        self.group_index(ADMIN)
            .is_some_and(|i| self.groups[i].members.iter().any(|m| m == name))
    }

    /// Who the processes of `name`'s session `session` are.
    pub fn cred(&self, name: &str, session: u32) -> Option<Cred> {
        let user = self.user(name)?;
        let groups: Vec<Gid> = self
            .groups
            .iter()
            .filter(|g| g.gid != user.gid && g.members.iter().any(|m| m == name))
            .map(|g| g.gid)
            .take(crate::MAX_GROUPS)
            .collect();
        Cred::new(user.uid, user.gid, &groups, session)
    }

    /// A new person, with a group of their own. The first is an administrator.
    pub fn add(&mut self, name: &str, full: &str, admin: bool) -> Result<Uid, AccountsError> {
        if !name_ok(name) || !full_ok(full) {
            return Err(AccountsError::Name);
        }
        if self.user(name).is_some() || self.group_index(name).is_some() {
            return Err(AccountsError::Taken);
        }
        // (`u16::MAX` is nobody.)
        if self.next == u16::MAX {
            return Err(AccountsError::Full);
        }
        let admin = admin || self.users.is_empty();
        let n = self.next;
        self.next += 1;
        self.users.push(User {
            name: name.into(),
            uid: Uid(n),
            gid: Gid(n),
            full: full.into(),
        });
        self.groups.push(Group {
            name: name.into(),
            gid: Gid(n),
            members: Vec::new(),
        });
        if admin {
            self.set_admin(name, true)?;
        }
        Ok(Uid(n))
    }

    fn only_admin(&self, name: &str) -> bool {
        self.is_admin(name)
            && !self
                .users
                .iter()
                .any(|u| u.name != name && self.is_admin(&u.name))
    }

    pub fn set_admin(&mut self, name: &str, admin: bool) -> Result<(), AccountsError> {
        if self.user(name).is_none() {
            return Err(AccountsError::NoUser);
        }
        if !admin && self.only_admin(name) {
            return Err(AccountsError::LastAdmin);
        }
        let i = self.group_index(ADMIN).ok_or(AccountsError::NoUser)?;
        let members = &mut self.groups[i].members;
        members.retain(|m| m != name);
        if admin {
            members.push(name.into());
        }
        Ok(())
    }

    /// Takes a person out of every group; their number is not given again.
    pub fn remove(&mut self, name: &str) -> Result<User, AccountsError> {
        let i = self
            .users
            .iter()
            .position(|u| u.name == name)
            .ok_or(AccountsError::NoUser)?;
        if self.only_admin(name) {
            return Err(AccountsError::LastAdmin);
        }
        let user = self.users.remove(i);
        self.groups.retain(|g| g.gid != user.gid);
        for g in &mut self.groups {
            g.members.retain(|m| m != name);
        }
        Ok(user)
    }
}

/// The stored passwords.
#[derive(Clone, Default)]
pub struct Shadow(Vec<(String, PasswordHash)>);

impl Shadow {
    pub fn parse(text: &str) -> Result<Shadow, AccountsError> {
        let mut all = Shadow::default();
        for (i, line) in text.lines().enumerate() {
            let (name, hash) = line
                .split_once(':')
                .filter(|(n, _)| name_ok(n) && all.get(n).is_none())
                .and_then(|(n, h)| Some((n, PasswordHash::parse(h)?)))
                .ok_or(AccountsError::Line(i + 1))?;
            all.0.push((name.into(), hash));
        }
        Ok(all)
    }

    pub fn get(&self, name: &str) -> Option<&PasswordHash> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, h)| h)
    }

    pub fn set(&mut self, name: &str, hash: PasswordHash) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, h)) => *h = hash,
            None => self.0.push((name.into(), hash)),
        }
    }

    /// The most memory checking one of these takes, in blocks.
    pub fn most_blocks(&self) -> usize {
        self.0
            .iter()
            .map(|(_, h)| h.params().blocks())
            .max()
            .unwrap_or(0)
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| n != name);
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (name, hash) in &self.0 {
            let _ = writeln!(out, "{name}:{hash}");
        }
        out
    }
}
