//! The argument of `chmod`: octal (`755`) or symbolic (`u+x,go=`), as GNU chmod reads it with
//! an empty umask (compared in `tests/chmod.rs`). Set-user-ID and set-group-ID do not exist.

use crate::Mode;

/// Why a mode argument was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChmodError {
    /// `s`, or an octal 4000 or 2000: SORAOS has no set-user-ID and no set-group-ID.
    SetId,
    /// Not a mode.
    Invalid,
}

/// What `spec` makes of `mode`; `dir` matters to `X`.
pub fn chmod(spec: &str, mode: Mode, dir: bool) -> Result<Mode, ChmodError> {
    if spec.starts_with(|c: char| c.is_ascii_digit()) {
        let n = u16::from_str_radix(spec, 8).map_err(|_| ChmodError::Invalid)?;
        if n & 0o6000 != 0 && n <= 0o7777 {
            return Err(ChmodError::SetId);
        }
        return Mode::new(n).ok_or(ChmodError::Invalid);
    }
    let mut bits = mode.bits();
    for clause in spec.split(',') {
        let mut c = clause.bytes().peekable();
        // Whom: the bits of each class, with the sticky bit on the others'.
        let mut who = 0;
        while let Some(&b) = c.peek() {
            who |= match b {
                b'u' => 0o700,
                b'g' => 0o070,
                b'o' => 0o007 | Mode::STICKY,
                b'a' => 0o777 | Mode::STICKY,
                _ => break,
            };
            c.next();
        }
        let who = if who == 0 { 0o777 | Mode::STICKY } else { who };
        let mut ops = 0;
        while let Some(op) = c.next() {
            if !matches!(op, b'+' | b'-' | b'=') {
                return Err(ChmodError::Invalid);
            }
            ops += 1;
            let mut perm = 0;
            while let Some(&b) = c.peek() {
                perm |= match b {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'X' if dir || bits & 0o111 != 0 => 0o111,
                    b'X' => 0,
                    b't' => Mode::STICKY,
                    b's' => return Err(ChmodError::SetId),
                    _ => break,
                };
                c.next();
            }
            let perm = perm & who;
            bits = match op {
                b'+' => bits | perm,
                b'-' => bits & !perm,
                _ => bits & !who | perm,
            };
        }
        if ops == 0 {
            return Err(ChmodError::Invalid);
        }
    }
    Mode::new(bits).ok_or(ChmodError::Invalid)
}
