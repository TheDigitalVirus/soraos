//! Names of files on foreign volumes, made safe and short enough for the rest of the system.
//!
//! A program that copies a folder joins the names it lists to paths, so a name from a disk must
//! never be `..` or hold a `/`; the terminal prints them, so they must not hold escape sequences;
//! and a directory entry has room for [`MAX`] bytes.
//!
//! Nor may two files of a folder come out with one name: a program would copy the first of them
//! twice and lose the other. So a name that cannot be shown as it is gets a mark that tells it
//! apart, eight digits computed from all of it: `caf\xe9.txt` next to `café.txt` is
//! `café~5ab3fb74.txt`. The same function gives the names of a listing and decides what a path
//! finds.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;

use crate::bytes;

/// Longest name in bytes (`sora_abi::limits::NAME_MAX`).
pub const MAX: usize = 255;
/// Longest extension kept after a mark.
const MAX_EXTENSION: usize = 16;

/// The name of a file as its volume has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Name {
    pub text: String,
    reading: Reading,
}

/// How `text` was made of what is on the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    /// It is all of it.
    Whole,
    /// Its bytes were taken for Latin-1: a name in UTF-8 may read the same.
    Latin1,
    /// What was not text is not in it; a hash of all of it.
    Broken(u32),
}

impl Name {
    pub fn new(text: String) -> Name {
        let reading = Reading::Whole;
        Name { text, reading }
    }

    /// UTF-8, or Latin-1 as older systems wrote them.
    pub fn from_bytes(raw: &[u8]) -> Name {
        match core::str::from_utf8(raw) {
            Ok(s) => Name::new(s.into()),
            Err(_) => Name {
                text: raw.iter().map(|&b| char::from(b)).collect(),
                reading: Reading::Latin1,
            },
        }
    }

    /// UTF-16 (little-endian), in which half a pair may stand alone.
    pub fn from_utf16(raw: &[u8]) -> Name {
        let units = raw.chunks_exact(2).map(|c| bytes::le16(c, 0).unwrap_or(0));
        let mut reading = Reading::Whole;
        let text = char::decode_utf16(units)
            .map(|c| {
                c.unwrap_or_else(|_| {
                    reading = Reading::Broken(hash(2, raw));
                    char::REPLACEMENT_CHARACTER
                })
            })
            .collect();
        Name { text, reading }
    }

    /// Whether its text is a guess, which a name in UTF-8 may have too.
    pub fn is_latin1(&self) -> bool {
        self.reading == Reading::Latin1
    }

    /// Whether a name in Latin-1 may read the same.
    pub fn is_utf8(&self) -> bool {
        self.reading == Reading::Whole && !self.text.is_ascii()
    }

    /// The name to list it and to find it by. With `mark`, it is marked even if there is no other
    /// reason. An empty one, `.` and `..`, which a damaged folder may have, are marked too: a file
    /// is never left out for its name.
    pub fn shown(&self, mark: bool) -> Cow<'_, str> {
        let text = self.text.as_str();
        let mark = mark || matches!(text, "" | "." | "..");
        let hash = match self.reading {
            Reading::Broken(h) => h,
            Reading::Whole | Reading::Latin1
                if !mark && text.len() <= MAX && !text.contains(is_unsafe) =>
            {
                return Cow::Borrowed(text);
            }
            Reading::Whole => hash(0, text.as_bytes()),
            Reading::Latin1 => hash(1, text.as_bytes()),
        };
        // The extension stays the last: programs go by it.
        let (stem, end) = match text.rsplit_once('.') {
            Some((s, e))
                if !s.is_empty()
                    && (1..=MAX_EXTENSION).contains(&e.len())
                    && !e.contains(is_unsafe) =>
            {
                (s, format!("~{hash:08x}.{e}"))
            }
            _ => (text, format!("~{hash:08x}")),
        };
        let mut shown = clean(stem, MAX.saturating_sub(end.len()));
        shown.push_str(&end);
        Cow::Owned(shown)
    }
}

fn is_unsafe(c: char) -> bool {
    c == '/' || c.is_control()
}

/// `text` without what is unsafe in a name, cut to `max` bytes.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let mut s = String::new();
    for c in text.chars() {
        let c = if is_unsafe(c) {
            char::REPLACEMENT_CHARACTER
        } else {
            c
        };
        if s.len().saturating_add(c.len_utf8()) > max {
            break;
        }
        s.push(c);
    }
    s
}

/// FNV-1a of `seed` and `b`.
fn hash(seed: u8, b: &[u8]) -> u32 {
    let step = |h: u32, b: &u8| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193);
    b.iter().fold(step(0x811c_9dc5, &seed), step)
}

/// Whether two names are the same where case does not matter (FAT, NTFS).
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || (!(a.is_ascii() && b.is_ascii())
            && a.chars()
                .flat_map(char::to_lowercase)
                .eq(b.chars().flat_map(char::to_lowercase)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(raw: &[u8]) -> String {
        Name::from_bytes(raw).shown(false).into_owned()
    }

    fn utf16(units: &[u16]) -> Name {
        let b: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        Name::from_utf16(&b)
    }

    #[test]
    fn names_are_safe() {
        for good in ["...", "relatório.txt", "a\u{fffd}b", "x~00000000.txt", ".x"] {
            assert_eq!(shown(good.as_bytes()), good);
        }
        let parts = |raw: &str| {
            let s = shown(raw.as_bytes());
            let (stem, rest) = s.split_once('~').unwrap();
            assert!(rest[..8].bytes().all(|b| b.is_ascii_hexdigit()), "{s}");
            (stem.to_string(), rest[8..].to_string())
        };
        let want = |a: &str, b: &str| (a.to_string(), b.to_string());
        for none in ["", ".", ".."] {
            assert_eq!(parts(none), want(none, ""));
        }
        assert_eq!(
            parts("../../etc/x"),
            want("..\u{fffd}..\u{fffd}etc\u{fffd}x", "")
        );
        assert_eq!(
            parts("\x1b[2J\u{9b}1mx\n.tar.gz"),
            want("\u{fffd}[2J\u{fffd}1mx\u{fffd}.tar", ".gz")
        );
        assert_eq!(parts("a.t\tt"), want("a.t\u{fffd}t", ""));
        assert_eq!(parts(".\0"), want(".\u{fffd}", ""));
    }

    #[test]
    fn long_names_are_cut_but_stay_apart() {
        assert_eq!(shown(&[b'n'; 255]), "n".repeat(255));
        for end in ["", ".jpeg"] {
            let long = |last: &str| shown(("日".repeat(99) + last + end).as_bytes());
            let (a, b) = (long("日"), long("本"));
            assert!(a.len() <= MAX && a.len() > MAX - 4, "{a}");
            assert!(a.starts_with("日日") && a.ends_with(end) && a != b, "{a}");
        }
        // What is that long is no extension.
        let odd = "a.".to_string() + &"b".repeat(300);
        let odd = shown(odd.as_bytes());
        assert!(odd.len() == MAX && odd.starts_with("a.bbb"), "{odd}");
    }

    /// Names that differ on the disk differ here, whatever about them cannot be shown.
    #[test]
    fn no_two_names_come_out_equal() {
        let marked = |raw: &[u8]| Name::from_bytes(raw).shown(true).into_owned();
        let mut all = vec![
            shown("café.txt".as_bytes()),
            marked(b"caf\xe9.txt"),
            // The same characters, as UTF-8 and as Latin-1.
            shown("\u{9b}é".as_bytes()),
            shown(b"\x9b\xe9"),
            shown("\u{2}é".as_bytes()),
            shown(b"\x02\xe9"),
            shown(b"\x03\xe9"),
        ];
        for c in (1..=0x1f).chain([b'/', 0x7f]) {
            all.push(shown(&[b"nota", &[c][..], b".txt"].concat()));
        }
        // Halves of pairs, among them, one that is a character of its own, and a control one.
        for c in [0xd800, 0xd801, 0xdc00, 0xfffd, 0x1b] {
            let n = utf16(&[0x6e, c, 0x2e, 0x74]);
            all.push(n.shown(false).into_owned());
        }
        for (i, a) in all.iter().enumerate() {
            assert!(!a.contains(is_unsafe) && a.len() <= MAX, "{a}");
            assert!(!all[..i].contains(a), "{a} twice");
        }
    }

    #[test]
    fn latin1_reads_as_it_was_meant() {
        assert_eq!(shown(b"relat\xf3rio.doc"), "relatório.doc");
        assert!(Name::from_bytes(b"\xf3").is_latin1());
        assert!(Name::from_bytes("ó".as_bytes()).is_utf8());
        assert!(!Name::from_bytes(b"o").is_utf8() && !Name::from_bytes(b"o").is_latin1());
    }

    #[test]
    fn case_does_not_matter() {
        assert!(same("README.TXT", "readme.txt"));
        assert!(same("RELATÓRIO", "relatório"));
        assert!(!same("a", "b") && !same("a", "á") && !same("a", "aa"));
    }

    #[test]
    fn utf16_text() {
        let units: Vec<u16> = "ção \u{1f600}".encode_utf16().collect();
        assert_eq!(utf16(&units), Name::new("ção \u{1f600}".into()));
        // Half a pair, a letter, and an odd byte.
        let n = Name::from_utf16(&[0x00, 0xd8, 0x41, 0x00, 0x7a]);
        assert_eq!(n.text, "\u{fffd}A");
        assert!(n.shown(false).starts_with("\u{fffd}A~"));
    }
}
