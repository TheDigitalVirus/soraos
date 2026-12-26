//! Error codes as sentences people can act on.

use alloc::format;
use alloc::string::String;

use sora_rt::error::Error;

/// Why something failed, as the second half of a sentence.
pub fn reason(e: Error) -> String {
    let s = match e {
        Error::NOT_FOUND => "it no longer exists.",
        Error::ALREADY_EXISTS => "an item with that name already exists.",
        Error::READ_ONLY => "this location is read-only.",
        Error::NO_SPACE => "there isn\u{2019}t enough free space on the disk.",
        Error::NOT_EMPTY => "the folder is not empty.",
        Error::NAME_TOO_LONG => "the name is too long (255 bytes at most).",
        Error::INVALID => "the name is not valid.",
        Error::NOT_DIR => "it is not a folder.",
        Error::IS_DIR => "it is a folder.",
        Error::ACCESS => "permission was denied.",
        Error::NO_MEMORY => "the system is out of memory.",
        Error::IO => "the disk reported an error.",
        Error::BAD_ELF => "it is not a program SORAOS can run.",
        Error::CROSS_DEVICE => "it is on another disk.",
        Error::LIMIT => "a system limit was reached.",
        Error::UNSUPPORTED => "SORAOS can\u{2019}t read this kind of item.",
        e => return format!("of an unexpected error ({}).", e.name()),
    };
    String::from(s)
}

/// `Couldn't copy “a.txt”: there isn't enough free space on the disk.`
pub fn failed(verb: &str, name: &str, e: Error) -> String {
    let r = reason(e);
    if r.starts_with("of ") {
        format!("Couldn\u{2019}t {verb} \u{201c}{name}\u{201d} because {r}")
    } else {
        format!("Couldn\u{2019}t {verb} \u{201c}{name}\u{201d}: {r}")
    }
}

/// `“a.txt” was copied, but the disk says that it may be damaged.`
pub fn doubtful(name: &str) -> String {
    format!("\u{201c}{name}\u{201d} was copied, but the disk says that it may be damaged.")
}

/// ` What it should replace was kept: the copy is “a (2).txt”.`
pub fn beside(name: &str) -> String {
    format!(" What it should replace was kept: the copy is \u{201c}{name}\u{201d}.")
}
