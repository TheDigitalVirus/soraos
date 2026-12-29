//! Owners, modes, credentials and the rules between them.

use core::fmt;
use core::ops::BitOr;

/// A user's number.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Uid(pub u16);

/// A group's number. Another type than [`Uid`], so that one never passes for the other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Gid(pub u16);

impl Uid {
    pub const ROOT: Uid = Uid(0);
}

impl Gid {
    pub const ROOT: Gid = Gid(0);
    /// Who may use `sudo`, and read the disks of other systems.
    pub const ADMIN: Gid = Gid(10);
}

/// What is wanted of a file: any of [`READ`](Access::READ), [`WRITE`](Access::WRITE) and
/// [`EXEC`](Access::EXEC) together (`|`). For a directory: to list it, to change what is in it,
/// to go through it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Access(u8);

impl Access {
    pub const EXEC: Access = Access(1);
    pub const WRITE: Access = Access(2);
    pub const READ: Access = Access(4);
}

impl BitOr for Access {
    type Output = Access;
    fn bitor(self, other: Access) -> Access {
        Access(self.0 | other.0)
    }
}

/// What the owner, the group and the others may do, and the sticky bit.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode(u16);

impl Mode {
    /// In such a directory only a file's owner, the directory's owner and root may remove or
    /// rename the file.
    pub const STICKY: u16 = 0o1000;

    /// `None` with any bit but the nine permissions and the sticky bit: SORAOS has no
    /// set-user-ID (0o4000) and no set-group-ID (0o2000).
    pub const fn new(bits: u16) -> Option<Mode> {
        if bits & !0o1777 == 0 {
            Some(Mode(bits))
        } else {
            None
        }
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn is_sticky(self) -> bool {
        self.0 & Mode::STICKY != 0
    }
}

/// As `ls -l` shows it, after the letter of the kind: `rwxr-x--t`.
impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = *b"rwxrwxrwx";
        for (i, c) in s.iter_mut().enumerate() {
            if self.0 & 0o400 >> i == 0 {
                *c = b'-';
            }
        }
        if self.is_sticky() {
            s[8] = if s[8] == b'x' { b't' } else { b'T' };
        }
        f.pad(core::str::from_utf8(&s).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mode({:04o})", self.0)
    }
}

/// The one thing about a file, other than its [`Perm`], that a rule looks at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

/// Whose a file is and what its mode says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Perm {
    pub owner: Uid,
    pub group: Gid,
    pub mode: Mode,
}

/// The groups of a process, besides its first one.
pub const MAX_GROUPS: usize = 16;

/// Who a process is. Made once, when the process is, and never changed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cred {
    uid: Uid,
    gid: Gid,
    /// In order; the first `count` count.
    groups: [Gid; MAX_GROUPS],
    count: u8,
    session: u32,
}

impl Cred {
    /// Who the kernel is, and what it starts by itself.
    pub const ROOT: Cred = Cred {
        uid: Uid::ROOT,
        gid: Gid::ROOT,
        groups: [Gid::ROOT; MAX_GROUPS],
        count: 0,
        session: 0,
    };

    /// `groups` in any order; `None` with more than [`MAX_GROUPS`]. `session` is one login: what
    /// ends when it ends.
    pub fn new(uid: Uid, gid: Gid, groups: &[Gid], session: u32) -> Option<Cred> {
        let mut all = [Gid::ROOT; MAX_GROUPS];
        all.get_mut(..groups.len())?.copy_from_slice(groups);
        all[..groups.len()].sort_unstable();
        Some(Cred {
            uid,
            gid,
            groups: all,
            count: groups.len() as u8,
            session,
        })
    }

    pub fn uid(&self) -> Uid {
        self.uid
    }

    /// The group of the files this process makes.
    pub fn gid(&self) -> Gid {
        self.gid
    }

    pub fn groups(&self) -> &[Gid] {
        &self.groups[..self.count as usize]
    }

    pub fn session(&self) -> u32 {
        self.session
    }

    pub fn is_root(&self) -> bool {
        self.uid == Uid::ROOT
    }

    pub fn is_in(&self, group: Gid) -> bool {
        self.gid == group || self.groups().binary_search(&group).is_ok()
    }

    /// Whether `want`, all of it, is allowed on a file.
    ///
    /// **One** class counts: the owner's bits for the owner, else the group's for who is in the
    /// group, else the others'. So the owner of a file of mode 077 may not read it. Root may do
    /// anything, but not run a file that nobody may run.
    pub fn allowed(&self, file: &Perm, kind: Kind, want: Access) -> bool {
        let mode = file.mode.0;
        let want = want.0 as u16;
        // What everybody may do (nearly every directory on the way to a file): nobody need be
        // looked up.
        if mode & (mode >> 3) & (mode >> 6) & want == want {
            return true;
        }
        if self.is_root() {
            return kind == Kind::Dir || want & Access::EXEC.0 as u16 == 0 || mode & 0o111 != 0;
        }
        let class = if file.owner == self.uid {
            mode >> 6
        } else if self.is_in(file.group) {
            mode >> 3
        } else {
            mode
        };
        class & want == want
    }

    /// Whether files may be made in `dir`.
    pub fn may_create(&self, dir: &Perm) -> bool {
        self.allowed(dir, Kind::Dir, Access::WRITE | Access::EXEC)
    }

    /// Whether a file of `owner` may be removed from `dir` or renamed there. What the file's own
    /// mode says does not matter.
    pub fn may_remove(&self, dir: &Perm, owner: Uid) -> bool {
        self.may_create(dir)
            && (!dir.mode.is_sticky()
                || self.is_root()
                || self.uid == owner
                || self.uid == dir.owner)
    }

    /// Whether the mode and the times of a file of `owner` may be set.
    pub fn may_chmod(&self, owner: Uid) -> bool {
        self.is_root() || self.uid == owner
    }

    /// Whether `file` may be given to `owner` and `group`; the ones it has already count as no
    /// change. Only root gives files away; an owner may choose among their own groups.
    pub fn may_chown(&self, file: &Perm, owner: Uid, group: Gid) -> bool {
        self.is_root()
            || (self.uid == file.owner
                && owner == file.owner
                && (group == file.group || self.is_in(group)))
    }
}
