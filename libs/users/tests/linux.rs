//! The rules against a running Linux, which `linux.py` asked: every mode, for the owner, the
//! group and the others, each access alone and together; removing, chown and chmod.

use sora_users::{Access, Cred, Gid, Kind, Mode, Perm, Uid};

const OWNER: Uid = Uid(1000);
const GROUP: Gid = Gid(100);

/// The same people as in `linux.py`.
fn who(name: &str) -> Cred {
    let (uid, gid, groups): (u16, u16, &[u16]) = match name {
        "root" => (0, 0, &[]),
        "owner" => (1000, 1000, &[]),
        "owner-in-group" => (1000, 100, &[7]),
        "group" => (1001, 100, &[]),
        "other-group" => (1001, 1001, &[300, 5, 100]),
        "other" => (1002, 1002, &[5, 99, 101]),
        _ => panic!("{name}"),
    };
    let groups: Vec<Gid> = groups.iter().map(|g| Gid(*g)).collect();
    Cred::new(Uid(uid), Gid(gid), &groups, 1).unwrap()
}

fn perm(owner: Uid, group: Gid, mode: u16) -> Perm {
    Perm {
        owner,
        group,
        mode: Mode::new(mode).unwrap(),
    }
}

#[test]
fn same_as_linux() {
    const R: Access = Access::READ;
    const W: Access = Access::WRITE;
    const X: Access = Access::EXEC;
    let mut seen = [0; 4];
    for line in include_str!("linux.txt").lines().skip(1) {
        let f: Vec<&str> = line.split(' ').collect();
        let n = |i: usize| f[i].parse::<u16>().unwrap();
        match f[0] {
            "mode" => {
                let kind = if f[1] == "dir" { Kind::Dir } else { Kind::File };
                let me = who(f[2]);
                let digits = f[3].chars().zip(f[4].chars());
                for (mode, (one, both)) in digits.enumerate() {
                    let file = perm(OWNER, GROUP, mode as u16);
                    let one = one.to_digit(8).unwrap();
                    let both = both.to_digit(16).unwrap();
                    for (want, linux) in [
                        (R, one & 4),
                        (W, one & 2),
                        (X, one & 1),
                        (R | W, both & 1),
                        (R | X, both & 2),
                        (W | X, both & 4),
                        (R | W | X, both & 8),
                    ] {
                        let ours = me.allowed(&file, kind, want);
                        assert_eq!(ours, linux != 0, "{} {} {mode:o} {want:?}", f[1], f[2]);
                        seen[0] += 1;
                    }
                }
            }
            "remove" => {
                let mode = u16::from_str_radix(f[1], 8).unwrap();
                let dir = perm(Uid(n(2)), GROUP, mode);
                let ours = who(f[4]).may_remove(&dir, Uid(n(3)));
                assert_eq!(ours as u16, n(5), "{line}");
                seen[1] += 1;
            }
            "chown" => {
                let file = perm(OWNER, GROUP, 0o644);
                let ours = who(f[1]).may_chown(&file, Uid(n(2)), Gid(n(3)));
                assert_eq!(ours as u16, n(4), "{line}");
                seen[2] += 1;
            }
            "chmod" => {
                assert_eq!(who(f[1]).may_chmod(OWNER) as u16, n(2), "{line}");
                seen[3] += 1;
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(seen, [2 * 6 * 512 * 7, 7 * 3 * 4 * 6, 6 * 3 * 6, 6]);
}
