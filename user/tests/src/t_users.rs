//! Two users on one machine: everything one must not do to the other's files and processes is
//! refused by the kernel. The suite is root; it starts itself as alice and as bob.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_rt::abi::{UserSpec, fs as vfs, rights};
use sora_rt::process::{self, Command, Process};
use sora_rt::{AsHandle, Error, Handle, fs, println, service, sys};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "users::files_of_another",
        f: files_of_another,
    },
    Test {
        name: "users::processes_and_services",
        f: processes_and_services,
    },
];

const ALICE: u16 = 1000;
const BOB: u16 = 1001;
const PEOPLE: u16 = 100;

const BASE: &str = "/data/utest-users";

fn path(p: &str) -> String {
    format!("{BASE}/{p}")
}

fn user(uid: u16) -> UserSpec {
    UserSpec {
        uid,
        gid: PEOPLE,
        count: 0,
        _reserved: 0,
        session: u32::from(uid),
        groups: [0; 16],
    }
}

/// Starts this program as `uid` in mode `users.<mode>`.
fn run_as(res: &Handle, uid: u16, mode: &str, handles: Vec<Handle>) -> Process {
    let mode = format!("child:users.{mode}");
    let mut cmd = Command::new("/bin/tests").arg(&mode).user(res, user(uid));
    for h in handles {
        cmd = cmd.handle(h);
    }
    cmd.spawn().expect("spawn as another user")
}

fn own(p: &str, uid: u16, mode: u32) {
    check_eq!(
        fs::chown(p, Some(u32::from(uid)), Some(u32::from(PEOPLE))),
        Ok(())
    );
    check_eq!(fs::chmod(p, mode), Ok(()));
}

/// The owner, group and mode of `p`.
fn owned(p: &str) -> Option<(u32, u32, u32)> {
    fs::metadata(p).ok().map(|m| (m.uid, m.gid, m.mode))
}

/// Root's tree: a private and a public file of alice's, and a shared folder with the sticky bit.
fn prepare() {
    let _ = fs::remove_dir_all(BASE);
    check_eq!(fs::create_dir(BASE), Ok(()));
    check_eq!(fs::chmod(BASE, 0o755), Ok(()));
    for (dir, mode) in [("private", 0o700), ("public", 0o755), ("shared", 0o1777)] {
        check_eq!(fs::create_dir(&path(dir)), Ok(()));
        own(&path(dir), ALICE, mode);
    }
    for (file, mode) in [
        ("private/diary", 0o644),
        ("public/note", 0o644),
        ("public/secret", 0o600),
        ("shared/alices", 0o666),
    ] {
        check_eq!(fs::write(&path(file), "alice"), Ok(()));
        own(&path(file), ALICE, mode);
    }
}

fn files_of_another() {
    let Some(res) = crate::t_polish::resource() else {
        check!(false, "init did not lend the suite a resource");
        return;
    };
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir()) {
        println!("  skipped: no /data");
        return;
    }
    prepare();
    check_eq!(run_as(res, BOB, "bob", Vec::new()).wait(), Ok(0));
    // Nothing bob tried left a trace.
    for (file, mode) in [
        ("private/diary", 0o644),
        ("public/note", 0o644),
        ("public/secret", 0o600),
        ("shared/alices", 0o666),
    ] {
        let p = path(file);
        check_eq!(
            owned(&p),
            Some((ALICE as u32, PEOPLE as u32, mode)),
            "{}",
            p
        );
    }
    check_eq!(
        fs::read_to_string(&path("public/note")),
        Ok(String::from("alice"))
    );
    check_eq!(
        owned(&path("shared/bobs")),
        Some((BOB as u32, PEOPLE as u32, 0o600))
    );
    check_eq!(run_as(res, ALICE, "alice", Vec::new()).wait(), Ok(0));
    check_eq!(fs::remove_dir_all(BASE), Ok(()));
}

/// Runs as bob.
fn bob() {
    let me = process::whoami().expect("whoami");
    check_eq!((me.uid, me.gid, me.session), (BOB, PEOPLE, u32::from(BOB)));
    let no = Err(Error::ACCESS);
    let open = |p: &str, flags: u32| sys::fs_open(p, flags).map(|_| ());

    // A folder without `x` for him: nothing behind it, not even whether a name is there.
    for p in [path("private/diary"), path("private/nothing")] {
        check_eq!(fs::metadata(&p).map(|_| ()), no, "stat {}", p);
        check_eq!(open(&p, vfs::READ), no, "read {}", p);
        check_eq!(open(&p, vfs::WRITE | vfs::CREATE), no, "create {}", p);
        check_eq!(fs::remove_file(&p), no, "unlink {}", p);
        check_eq!(fs::create_dir(&p), no, "mkdir {}", p);
        check_eq!(
            fs::rename(&p, &path("shared/taken")),
            no,
            "rename out {}",
            p
        );
        check_eq!(fs::chmod(&p, 0o777), no, "chmod {}", p);
    }
    check_eq!(open(&path("private"), vfs::READ | vfs::DIRECTORY), no);

    // A folder he may read: he reads the public file and changes nothing.
    let note = path("public/note");
    check_eq!(fs::read_to_string(&note), Ok(String::from("alice")));
    check!(fs::read_dir(&path("public")).is_ok());
    for flags in [
        vfs::WRITE,
        vfs::READ | vfs::WRITE,
        vfs::WRITE | vfs::TRUNC,
        vfs::WRITE | vfs::APPEND,
        vfs::WRITE | vfs::CREATE,
    ] {
        check_eq!(open(&note, flags), no, "open note {:#x}", flags);
    }
    check_eq!(open(&path("public/secret"), vfs::READ), no);
    check_eq!(open(&path("public/new"), vfs::WRITE | vfs::CREATE), no);
    check_eq!(fs::create_dir(&path("public/dir")), no);
    check_eq!(fs::remove_file(&note), no);
    check_eq!(fs::rename(&note, &path("public/other")), no);
    check_eq!(fs::rename(&note, &path("shared/taken")), no);
    check_eq!(fs::chmod(&note, 0o666), no);
    check_eq!(fs::chown(&note, Some(u32::from(BOB)), None), no);
    check_eq!(fs::chown(&note, None, Some(u32::from(PEOPLE))), no);
    // A handle for reading does not set times.
    let f = fs::File::open(&note).expect("open note");
    check_eq!(f.set_modified(1), no);

    // The sticky folder: his own files are his, alice's stay where they are.
    let mine = path("shared/bobs");
    let flags = vfs::WRITE | vfs::CREATE | vfs::EXCL | vfs::create_mode(0o600);
    check_eq!(open(&mine, flags), Ok(()));
    let theirs = path("shared/alices");
    check_eq!(fs::remove_file(&theirs), no);
    check_eq!(fs::rename(&theirs, &path("shared/moved")), no);
    check_eq!(fs::rename(&mine, &theirs), no);
    check_eq!(fs::chmod(&theirs, 0o600), no);

    // Making files of another's, and writing only what one asked to write.
    check_eq!(fs::chown(&mine, Some(u32::from(ALICE)), None), no);
    let w = fs::OpenOptions::new()
        .write(true)
        .open(&mine)
        .expect("write only");
    check_eq!(w.read(&mut [0; 4]).map(|_| ()), no);

    // Nobody starts a program as somebody else without the right.
    let res = Command::new("/bin/true")
        .user(w.as_handle(), user(ALICE))
        .spawn();
    check!(res.is_err(), "spawned as alice without SET_USER");
}

/// Runs as alice: what is hers she may still do.
fn alice() {
    let p = path("private/diary");
    check_eq!(fs::read_to_string(&p), Ok(String::from("alice")));
    check_eq!(fs::write(&p, "again"), Ok(()));
    check_eq!(fs::chmod(&p, 0o400), Ok(()));
    check_eq!(fs::write(&p, "more"), Err(Error::ACCESS));
    check_eq!(fs::read_to_string(&p), Ok(String::from("again")));
    // Her folder is sticky: she empties it of anybody's files.
    check_eq!(fs::remove_file(&path("shared/bobs")), Ok(()));
    check_eq!(fs::remove_file(&p), Ok(()));
}

fn processes_and_services() {
    let Some(res) = crate::t_polish::resource() else {
        check!(false, "init did not lend the suite a resource");
        return;
    };
    // A service learns who connected from the kernel, not from the client.
    let l = service::register("utest.users").expect("register");
    let root = crate::child("block", &[], Vec::new(), None);
    let opener = res
        .duplicate(rights::BASIC | rights::OPEN_PROCESS)
        .expect("duplicate");
    let pid = format!("{}", root.pid());
    let mode = String::from("child:users.open");
    let child = Command::new("/bin/tests")
        .arg(&mode)
        .arg(&pid)
        .user(res, user(BOB))
        .handle(opener)
        .spawn()
        .expect("spawn as bob");
    check_eq!(child.wait(), Ok(0));
    let (_, peer) = l.try_accept_peer().expect("bob connected");
    check_eq!(
        (peer.uid, peer.gid, peer.session),
        (BOB, PEOPLE, u32::from(BOB))
    );
    check_eq!(peer.pid, child.pid());
    check_eq!(root.try_wait(), Ok(None));
    let _ = root.kill();
    let _ = root.wait();
}

/// Runs as bob, with a resource that opens processes; the argument is one of root's.
fn open_processes(args: &[&str]) {
    let res = process::take_startup_handle(0).expect("resource");
    let theirs: u64 = args.first().and_then(|a| a.parse().ok()).expect("pid");
    check_eq!(
        Process::open(&res, theirs, rights::SAME).map(|_| ()),
        Err(Error::ACCESS)
    );
    let mine = crate::child("block", &[], Vec::new(), None);
    let opened = Process::open(&res, mine.pid(), rights::SAME).expect("his own child");
    check!(opened.info().is_ok_and(|i| i.uid == u32::from(BOB)));
    let _ = mine.kill();
    let _ = mine.wait();
    let _ = service::connect("utest.users").expect("connect");
}

pub fn child(mode: &str, args: &[&str]) -> i32 {
    match mode {
        "bob" => bob(),
        "alice" => alice(),
        "open" => open_processes(args),
        _ => return 2,
    }
    0
}
