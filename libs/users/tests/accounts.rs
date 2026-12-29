//! The accounts as they are kept in text, and what may be done to them.

use sora_users::accounts::{Accounts, AccountsError as E, Shadow};
use sora_users::password::PasswordHash;
use sora_users::{Gid, Uid};

fn with(names: &[&str]) -> Accounts {
    let mut a = Accounts::new();
    for n in names {
        a.add(n, "", false).unwrap();
    }
    a
}

#[test]
fn the_first_account_is_an_administrator_and_numbers_start_at_1000() {
    let a = with(&["ana", "bia"]);
    let (ana, bia) = (a.user("ana").unwrap(), a.user("bia").unwrap());
    assert_eq!((ana.uid, ana.gid), (Uid(1000), Gid(1000)));
    assert_eq!((bia.uid, bia.gid), (Uid(1001), Gid(1001)));
    assert!(a.is_admin("ana"));
    assert!(!a.is_admin("bia"));
}

#[test]
fn a_number_is_never_given_again() {
    let mut a = with(&["ana", "bia"]);
    a.remove("bia").unwrap();
    assert_eq!(a.add("caio", "", false), Ok(Uid(1002)));
    // Not even after being written and read.
    a.remove("caio").unwrap();
    let mut b = Accounts::parse(&a.users_text(), &a.groups_text()).unwrap();
    assert_eq!(b.add("davi", "", false), Ok(Uid(1003)));
}

#[test]
fn text_and_back() {
    let mut a = with(&["ana"]);
    a.add("bia", "Bia Souza", true).unwrap();
    let (u, g) = (a.users_text(), a.groups_text());
    assert_eq!(u, "next:1002\nana:1000:1000:\nbia:1001:1001:Bia Souza\n");
    assert_eq!(g, "admin:10:ana,bia\nana:1000:\nbia:1001:\n");
    let b = Accounts::parse(&u, &g).unwrap();
    assert_eq!((b.users_text(), b.groups_text()), (u, g));
}

#[test]
fn names_that_cannot_be() {
    let mut a = with(&["ana"]);
    for bad in [
        "",
        "Ana",
        "1ana",
        "-a",
        "a:b",
        "a b",
        "a/b",
        "..",
        "root",
        "admin",
        "next",
        "abcdefghijklmnopqrstuvwxyz0123456",
    ] {
        assert_eq!(a.add(bad, "", false), Err(E::Name), "{bad:?}");
    }
    assert_eq!(a.add("ana", "", false), Err(E::Taken));
    for bad in ["a:b", "a\nb"] {
        assert_eq!(a.add("bia", bad, false), Err(E::Name), "{bad:?}");
    }
}

#[test]
fn the_last_administrator_stays() {
    let mut a = with(&["ana", "bia"]);
    assert_eq!(a.remove("ana"), Err(E::LastAdmin));
    assert_eq!(a.set_admin("ana", false), Err(E::LastAdmin));
    a.set_admin("bia", true).unwrap();
    assert_eq!(a.remove("ana").map(|u| u.uid), Ok(Uid(1000)));
    assert_eq!(a.remove("ana"), Err(E::NoUser));
}

#[test]
fn who_a_session_is() {
    let a = with(&["ana", "bia"]);
    let ana = a.cred("ana", 7).unwrap();
    assert_eq!(
        (ana.uid(), ana.gid(), ana.session()),
        (Uid(1000), Gid(1000), 7)
    );
    assert_eq!(ana.groups(), [Gid::ADMIN]);
    assert_eq!(a.cred("bia", 8).unwrap().groups(), []);
    assert!(a.cred("caio", 9).is_none());
    assert_eq!(a.user_name(Uid(1001)), Some("bia"));
    assert_eq!(a.group_name(Gid(10)), Some("admin"));
    assert_eq!(a.group_name(Gid(1000)), Some("ana"));
}

#[test]
fn a_damaged_file_is_not_read_in_part() {
    // What could not be read would be lost at the next write.
    for (users, line) in [
        ("next:1000\nana:x:1000:\n", 2),
        ("next:1000\nana:1000:1000\n", 2),
        ("ana:1000:1000:\n", 1),
        ("next:1002\nana:1000:1000:\nana:1001:1001:\n", 3),
        ("next:1002\nana:1000:1000:\nbia:1000:1001:\n", 3),
        ("next:1002\nana:0:0:\n", 2),
        ("next:1000\nana:1000:1000:\n", 2),
    ] {
        assert_eq!(
            Accounts::parse(users, "").map(|_| ()),
            Err(E::Line(line)),
            "{users:?}"
        );
    }
}

#[test]
fn stored_passwords() {
    let hash = "$argon2id$v=19$m=8,t=1,p=1$AAAAAAAAAAAAAAAAAAAAAA$\
                AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let mut s = Shadow::parse("").unwrap();
    assert!(s.get("ana").is_none());
    s.set("ana", PasswordHash::parse(hash).unwrap());
    assert_eq!(s.text(), format!("ana:{hash}\n"));
    assert!(Shadow::parse(&s.text()).unwrap().get("ana").is_some());
    s.remove("ana");
    assert_eq!(s.text(), "");
    assert_eq!(Shadow::parse("ana:secret\n").map(|_| ()), Err(E::Line(1)));
}
