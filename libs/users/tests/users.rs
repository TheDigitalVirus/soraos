//! What the comparison with Linux does not cover: the types and stored passwords.

use sora_users::password::{Block, DEFAULT, Params, PasswordHash, TooLittleMemory};
use sora_users::{Cred, Gid, MAX_GROUPS, Mode, Uid};

#[test]
fn modes_as_ls_shows_them() {
    for (bits, text) in [
        (0o755, "rwxr-xr-x"),
        (0o640, "rw-r-----"),
        (0, "---------"),
        (0o1777, "rwxrwxrwt"),
        (0o1776, "rwxrwxrwT"),
        (0o421, "r---w---x"),
    ] {
        assert_eq!(Mode::new(bits).unwrap().to_string(), text);
    }
}

#[test]
fn no_setuid_and_no_setgid() {
    assert!(Mode::new(0o1777).is_some());
    for bits in [0o4755, 0o2755, 0o6000, 0o10644, 0xffff] {
        assert_eq!(Mode::new(bits), None, "{bits:o}");
    }
}

#[test]
fn groups_are_bounded_and_found_in_any_order() {
    let many: Vec<Gid> = (0..MAX_GROUPS as u16)
        .rev()
        .map(|g| Gid(g * 3 + 1))
        .collect();
    let me = Cred::new(Uid(1000), Gid(1000), &many, 9).unwrap();
    for g in 0..60 {
        let want = many.contains(&Gid(g));
        assert_eq!(me.is_in(Gid(g)), want, "group {g}");
    }
    assert!(me.is_in(Gid(1000)));
    assert_eq!(
        (me.uid(), me.gid(), me.session()),
        (Uid(1000), Gid(1000), 9)
    );
    let more = [&many[..], &[Gid(77)]].concat();
    assert_eq!(Cred::new(Uid(1000), Gid(1000), &more, 9), None);
    // The places that are not in use are not a membership of group 0.
    let few = Cred::new(Uid(1000), Gid(1000), &[Gid(5)], 9).unwrap();
    assert!(!few.is_in(Gid::ROOT));
}

const PASSWORDS: [(&str, &str); 3] = [
    (
        "correct horse battery staple",
        "$argon2id$v=19$m=64,t=2,p=1$yMnKy8zNzs/Q0dLT1NXW1w$2VX/06URaP2WEnP7FzoGAQwFt+KIzIOdjhSV209W1lw",
    ),
    (
        "ação",
        "$argon2id$v=19$m=19456,t=2,p=1$yMnKy8zNzs/Q0dLT1NXW1w$QVvaRVp05Iju0lsjowNDz09oMIRDzqXGV2wIac9lWJU",
    ),
    (
        "",
        "$argon2id$v=19$m=32,t=1,p=4$yMnKy8zNzs/Q0dLT1NXW1w$6A6olISE06exrUM4raZaysV05pjmiU7qhuYyD/32rD8",
    ),
];

fn memory(p: Params) -> Vec<Block> {
    vec![Block::ZERO; p.blocks()]
}

/// Lines made by the reference implementation (`argon2-cffi`), read, checked and written back.
#[test]
fn passwords_of_the_reference_implementation() {
    for (password, line) in PASSWORDS {
        let h = PasswordHash::parse(line).unwrap();
        let mut mem = memory(h.params());
        assert_eq!(h.verify(password.as_bytes(), &mut mem), Ok(true), "{line}");
        assert_eq!(h.verify(b"something else", &mut mem), Ok(false));
        assert_eq!(h.to_string(), line);
    }
}

#[test]
fn a_new_password_round_trips() {
    let p = Params::new(32, 1, 1).unwrap();
    let mut mem = memory(p);
    let h = PasswordHash::new(b"secret", p, [7; 16], &mut mem).unwrap();
    let again = PasswordHash::parse(&h.to_string()).unwrap();
    assert_eq!(again.verify(b"secret", &mut mem), Ok(true));
    for wrong in [&b""[..], b"secre", b"secret ", b"Secret"] {
        assert_eq!(again.verify(wrong, &mut mem), Ok(false));
    }
    let other = PasswordHash::new(b"secret", p, [8; 16], &mut mem).unwrap();
    assert_ne!(other.to_string(), h.to_string(), "the salt counts");
    assert_eq!(h.verify(b"secret", &mut mem[1..]), Err(TooLittleMemory));
    assert_eq!(DEFAULT, Params::new(19456, 2, 1).unwrap());
    let shown = format!("{h:?}");
    assert!(!shown.contains(h.to_string().rsplit('$').next().unwrap()));
    assert!(!shown.contains("7, 7"), "{shown}");
}

/// Anything but the one spelling: every byte of a good line changed, cut or doubled either gives
/// a line that is written back the same, or nothing.
#[test]
fn damaged_lines_are_refused() {
    let good = PASSWORDS[0].1;
    assert!(PasswordHash::parse(good).is_some());
    for i in 0..good.len() {
        for c in (0x20..0x7f).map(char::from) {
            let bad = format!("{}{c}{}", &good[..i], &good[i + 1..]);
            if let Some(h) = PasswordHash::parse(&bad) {
                assert_eq!(h.to_string(), bad);
            }
        }
        assert!(PasswordHash::parse(&good[..i]).is_none(), "cut at {i}");
        let doubled = format!("{}{}", &good[..=i], &good[i..]);
        if let Some(h) = PasswordHash::parse(&doubled) {
            assert_eq!(h.to_string(), doubled);
        }
    }
    let (salt, tag) = ("yMnKy8zNzs/Q0dLT1NXW1w", good.rsplit('$').next().unwrap());
    let line = |price: &str| format!("$argon2id$v=19${price}${salt}${tag}");
    assert!(PasswordHash::parse(&line("m=64,t=2,p=1")).is_some());
    for price in [
        "m=064,t=2,p=1",
        "m=+64,t=2,p=1",
        "m=64,t=2,p=1,",
        "m=64,t=2",
        "t=2,m=64,p=1",
        "m=7,t=2,p=1",
        "m=64,t=0,p=1",
        "m=64,t=2,p=0",
        // Too dear: all the memory, or minutes.
        "m=262145,t=2,p=1",
        "m=64,t=17,p=1",
        "m=64,t=2,p=5",
        "m=99999999999,t=2,p=1",
    ] {
        assert!(PasswordHash::parse(&line(price)).is_none(), "{price}");
    }
    for bad in [
        format!("{good}$"),
        format!("{good}="),
        good.replace("argon2id", "argon2i"),
        good.replace("v=19", "v=16"),
        good.replace("yMnK", "yMné"),
        String::new(),
    ] {
        assert!(PasswordHash::parse(&bad).is_none(), "{bad}");
    }
}
