//! What `authd` decides: whether a password is right, who may change one and how long a wrong
//! one makes the next try wait. No I/O: the program brings the request, the caller the kernel
//! named, the time and the random salt.
//!
//! The wait is counted for each pair of caller and name, so one user guessing does not hold up
//! another. A name that does not exist costs the same computation, waits the same and gets the
//! same answer as a wrong password.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Uid;
use crate::accounts::{Accounts, Shadow};
use crate::password::{Block, Params, PasswordHash, SALT_LEN};

pub const PASSWORD_MIN: usize = 6;
pub const PASSWORD_MAX: usize = 128;
const NAME_MAX: usize = 32;
/// The longest message a request takes.
pub const REQUEST_MAX: usize = 2 + NAME_MAX + 2 * (2 + PASSWORD_MAX);

const SECOND: u64 = 1_000_000_000;
const LONGEST_WAIT: u32 = 30;
/// A count of failures is forgotten after this much quiet.
const FORGET: u64 = 600 * SECOND;
/// The names one caller has counts of their own for; further ones share a count.
const NAMES_PER_CALLER: usize = 16;

#[derive(Clone, PartialEq, Eq)]
pub enum Request<'a> {
    /// Is this the password of `name`?
    Check { name: &'a str, password: &'a [u8] },
    /// `old` is not asked of root.
    SetPassword {
        name: &'a str,
        old: &'a [u8],
        new: &'a [u8],
    },
}

/// Never the passwords.
impl core::fmt::Debug for Request<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Request::Check { name, .. } => write!(f, "Check({name:?}, ..)"),
            Request::SetPassword { name, .. } => write!(f, "SetPassword({name:?}, ..)"),
        }
    }
}

const CHECK: u8 = 1;
const SET: u8 = 2;

impl<'a> Request<'a> {
    /// The bytes written to `out`; `None` if a field is too long or `out` too small.
    pub fn encode(&self, out: &mut [u8]) -> Option<usize> {
        let (op, name, fields): (u8, &str, [Option<&[u8]>; 2]) = match *self {
            Request::Check { name, password } => (CHECK, name, [Some(password), None]),
            Request::SetPassword { name, old, new } => (SET, name, [Some(old), Some(new)]),
        };
        if name.len() > NAME_MAX {
            return None;
        }
        let mut n = 0;
        let mut put = |bytes: &[u8]| {
            out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        };
        put(&[op, name.len() as u8])?;
        put(name.as_bytes())?;
        for field in fields.into_iter().flatten() {
            put(&u16::try_from(field.len()).ok()?.to_le_bytes())?;
            put(field)?;
        }
        Some(n)
    }

    pub fn decode(message: &'a [u8]) -> Option<Request<'a>> {
        let [op, len, rest @ ..] = message else {
            return None;
        };
        let (name, mut rest) = rest.split_at_checked(usize::from(*len))?;
        if name.len() > NAME_MAX {
            return None;
        }
        let name = core::str::from_utf8(name).ok()?;
        let mut field = || {
            let (len, tail) = rest.split_first_chunk::<2>()?;
            let (field, tail) = tail.split_at_checked(usize::from(u16::from_le_bytes(*len)))?;
            rest = tail;
            Some(field)
        };
        let request = match *op {
            CHECK => Request::Check {
                name,
                password: field()?,
            },
            SET => Request::SetPassword {
                name,
                old: field()?,
                new: field()?,
            },
            _ => return None,
        };
        rest.is_empty().then_some(request)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    /// The password is right.
    Done,
    /// The password was changed: `shadow` has to be written.
    Changed,
    /// A wrong password, or no such account.
    Denied,
    /// Not before this many seconds.
    Wait(u32),
    /// Not this caller's to ask.
    Forbidden,
    /// The new password is too short or too long.
    Unfit,
}

impl Reply {
    pub fn encode(self) -> [u8; 5] {
        let (tag, seconds) = match self {
            Reply::Done => (0, 0),
            Reply::Changed => (1, 0),
            Reply::Denied => (2, 0),
            Reply::Wait(s) => (3, s),
            Reply::Forbidden => (4, 0),
            Reply::Unfit => (5, 0),
        };
        let [a, b, c, d] = u32::to_le_bytes(seconds);
        [tag, a, b, c, d]
    }

    pub fn decode(message: &[u8]) -> Option<Reply> {
        let [tag, a, b, c, d] = *<&[u8; 5]>::try_from(message).ok()?;
        match tag {
            0 => Some(Reply::Done),
            1 => Some(Reply::Changed),
            2 => Some(Reply::Denied),
            3 => Some(Reply::Wait(u32::from_le_bytes([a, b, c, d]))),
            4 => Some(Reply::Forbidden),
            5 => Some(Reply::Unfit),
            _ => None,
        }
    }
}

struct Count {
    caller: Uid,
    /// `None`: the names that did not fit.
    name: Option<String>,
    failures: u32,
    until: u64,
}

/// The state `authd` keeps between requests.
pub struct Gate {
    params: Params,
    counts: Vec<Count>,
}

impl Gate {
    /// `params` is what new passwords are stored with, and what a name that does not exist
    /// costs.
    pub fn new(params: Params) -> Gate {
        Gate {
            params,
            counts: Vec::new(),
        }
    }

    /// The memory to lend [`handle`](Self::handle), in blocks.
    pub fn blocks(&self, shadow: &Shadow) -> usize {
        let stored = shadow.most_blocks();
        stored.max(self.params.blocks())
    }

    /// Answers `request` of the process whose user the kernel says is `caller`. `salt` is new
    /// and random for each call; `now` is a monotonic clock in nanoseconds.
    #[allow(clippy::too_many_arguments)]
    pub fn handle(
        &mut self,
        caller: Uid,
        request: Request<'_>,
        now: u64,
        salt: [u8; SALT_LEN],
        accounts: &Accounts,
        shadow: &mut Shadow,
        memory: &mut [Block],
    ) -> Reply {
        let root = caller == Uid::ROOT;
        match request {
            Request::Check { name, password } => self
                .verify(caller, name, password, now, accounts, shadow, memory)
                .unwrap_or(Reply::Done),
            Request::SetPassword { name, old, new } => {
                let own = accounts.user_name(caller) == Some(name);
                if !root && !own {
                    return Reply::Forbidden;
                }
                if !(PASSWORD_MIN..=PASSWORD_MAX).contains(&new.len()) {
                    return Reply::Unfit;
                }
                if root {
                    if accounts.user(name).is_none() {
                        return Reply::Denied;
                    }
                } else if let Some(refusal) =
                    self.verify(caller, name, old, now, accounts, shadow, memory)
                {
                    return refusal;
                }
                match PasswordHash::new(new, self.params, salt, memory) {
                    Ok(hash) => {
                        shadow.set(name, hash);
                        Reply::Changed
                    }
                    Err(_) => Reply::Denied,
                }
            }
        }
    }

    /// `None` when `password` is right.
    #[allow(clippy::too_many_arguments)]
    fn verify(
        &mut self,
        caller: Uid,
        name: &str,
        password: &[u8],
        now: u64,
        accounts: &Accounts,
        shadow: &Shadow,
        memory: &mut [Block],
    ) -> Option<Reply> {
        let at = self.count(caller, name, now);
        if let Some(c) = at.and_then(|i| self.counts.get(i))
            && now < c.until
        {
            let seconds = (c.until - now).div_ceil(SECOND);
            return Some(Reply::Wait(seconds as u32));
        }
        let stored = accounts.user(name).and_then(|_| shadow.get(name));
        let right = match stored {
            Some(hash) => hash.verify(password, memory) == Ok(true),
            None => {
                // The same work as for a name that exists.
                let _ = PasswordHash::new(password, self.params, [0; SALT_LEN], memory);
                false
            }
        };
        if right {
            if let Some(i) = at {
                self.counts.swap_remove(i);
            }
            return None;
        }
        let i = at.unwrap_or_else(|| self.insert(caller, name, now));
        if let Some(c) = self.counts.get_mut(i) {
            c.failures = c.failures.saturating_add(1);
            let wait = 1u32
                .checked_shl(c.failures - 1)
                .map_or(LONGEST_WAIT, |w| w.min(LONGEST_WAIT));
            c.until = now.saturating_add(u64::from(wait) * SECOND);
        }
        Some(Reply::Denied)
    }

    /// Whether `caller` has a count of its own for another name.
    fn has_room(&self, caller: Uid) -> bool {
        let named = |c: &&Count| c.caller == caller && c.name.is_some();
        self.counts.iter().filter(named).count() < NAMES_PER_CALLER
    }

    /// The count that speaks for `caller` and `name`, if one does yet.
    fn count(&mut self, caller: Uid, name: &str, now: u64) -> Option<usize> {
        self.counts.retain(|c| now < c.until.saturating_add(FORGET));
        let of = |name: Option<&str>| {
            self.counts
                .iter()
                .position(|c| c.caller == caller && c.name.as_deref() == name)
        };
        of(Some(name)).or_else(|| (!self.has_room(caller)).then(|| of(None)).flatten())
    }

    fn insert(&mut self, caller: Uid, name: &str, now: u64) -> usize {
        let name = self.has_room(caller).then(|| String::from(name));
        self.counts.push(Count {
            caller,
            name,
            failures: 0,
            until: now,
        });
        self.counts.len() - 1
    }
}
