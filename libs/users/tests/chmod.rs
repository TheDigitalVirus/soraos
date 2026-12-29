//! `chmod`'s argument against GNU chmod, which `chmod.py` asked.

use sora_users::{ChmodError, Mode, chmod};

fn mode(s: &str) -> Mode {
    Mode::new(u16::from_str_radix(s, 8).unwrap()).unwrap()
}

#[test]
fn same_as_gnu_chmod() {
    let mut seen = 0;
    for line in include_str!("chmod.txt").lines().skip(1) {
        let f: Vec<&str> = line.split(' ').collect();
        let got = chmod(f[2], mode(f[1]), f[0] == "d");
        assert_eq!(got, Ok(mode(f[3])), "{line}");
        seen += 1;
    }
    assert!(seen > 3000, "{seen}");
}

#[test]
fn what_is_refused() {
    let m = mode("644");
    for s in ["u+s", "g+s", "+s", "4755", "2755", "6000"] {
        assert_eq!(chmod(s, m, false), Err(ChmodError::SetId), "{s}");
    }
    for s in [
        "", "u", "rw", "8", "789", "17777", "u+q", "u+x,", ",", "z+r", "u+x g+w", "-1x",
    ] {
        assert_eq!(chmod(s, m, false), Err(ChmodError::Invalid), "{s:?}");
    }
}
