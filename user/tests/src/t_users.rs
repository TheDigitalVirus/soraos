//! Two users on one machine: everything one must not do to the other's files and processes is
//! refused by the kernel. The suite is root; it starts itself as alice and as bob.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_rt::abi::{UserSpec, fs as vfs, obj, rights};
use sora_rt::process::{self, Command, Process};
use sora_rt::secret::{LAUNCH_RIGHTS, SecretKeeper};
use sora_rt::time::{Duration, Instant};
use sora_rt::{AsHandle, Error, Handle, fs, println, service, sys};
use sora_users::auth::{Reply, Request};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "users::files_of_another",
        f: files_of_another,
    },
    Test {
        name: "users::power_is_a_right_of_its_own",
        f: power_is_a_right_of_its_own,
    },
    Test {
        name: "users::secrets_of_another",
        f: secrets_of_another,
    },
    Test {
        name: "users::accounts_and_authd",
        f: accounts_and_authd,
    },
    Test {
        name: "users::a_folder_for_each_person",
        f: a_folder_for_each_person,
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

/// `MANAGE` (what a session needs for the machine's volume) neither turns the machine off nor
/// changes its network. A kernel that let it would stop this suite in the middle.
fn power_is_a_right_of_its_own() {
    let Some(res) = crate::t_polish::resource() else {
        check!(false, "init did not lend the suite a resource");
        return;
    };
    let manage = res
        .duplicate(rights::BASIC | rights::MANAGE)
        .expect("MANAGE");
    check_eq!(
        sys::net_configure(manage.raw(), &Default::default()),
        Err(Error::ACCESS)
    );
    check_eq!(sys::sys_poweroff(manage.raw(), 0), Err(Error::ACCESS));
}

/// Each person has a secret store of their own; root's is another too.
fn secrets_of_another() {
    let Some(res) = crate::t_polish::resource() else {
        check!(false, "init did not lend the suite a resource");
        return;
    };
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir()) {
        println!("  skipped: no /data");
        return;
    }
    let keeper = || res.duplicate(LAUNCH_RIGHTS).expect("the store's right");
    let as_user = |uid, mode: &str| run_as(res, uid, mode, alloc::vec![keeper()]).wait();
    let mine = SecretKeeper::from_handle(keeper()).expect("keeper");
    check_eq!(mine.write("utest-mine", b"root's"), Ok(()));
    // A record may be named like a person's number.
    check_eq!(mine.write("u1000", b"root's too"), Ok(()));
    check_eq!(as_user(ALICE, "keeps"), Ok(0));
    check_eq!(as_user(BOB, "spies"), Ok(0));
    check_eq!(as_user(ALICE, "finds"), Ok(0));
    let read = |name: &str| mine.read(name).map(|b| b.as_slice().to_vec());
    check_eq!(read("utest-mine"), Ok(b"root's".to_vec()));
    check_eq!(read("u1000"), Ok(b"root's too".to_vec()));
    check_eq!(read("utest-alices"), Err(Error::NOT_FOUND));
    check_eq!(mine.remove("utest-mine"), Ok(()));
    check_eq!(mine.remove("u1000"), Ok(()));
}

const AUTH_DIR: &str = "/data/utest-auth";
const AUTH: &str = "utest-auth";

fn ran(program: &str, args: &[&str]) -> Result<i64, Error> {
    let mut cmd = Command::new(program).arg("--dir").arg(AUTH_DIR);
    if program == "/bin/useradd" {
        cmd = cmd.arg("--data").arg(AUTH_DIR);
    }
    for a in args {
        cmd = cmd.arg(a);
    }
    cmd.spawn()?.wait()
}

fn ask(request: Request) -> Option<Reply> {
    authd::ask(AUTH, &request).ok()
}

fn check(name: &str, password: &str) -> Option<Reply> {
    ask(Request::Check {
        name,
        password: password.as_bytes(),
    })
}

fn set(name: &str, old: &str, new: &str) -> Option<Reply> {
    ask(Request::SetPassword {
        name,
        old: old.as_bytes(),
        new: new.as_bytes(),
    })
}

/// The account commands, and `authd` over them, on a folder of the test's own.
fn accounts_and_authd() {
    let Some(res) = crate::t_polish::resource() else {
        check!(false, "init did not lend the suite a resource");
        return;
    };
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir()) {
        println!("  skipped: no /data");
        return;
    }
    let _ = fs::remove_dir_all(AUTH_DIR);
    check_eq!(fs::create_dir(AUTH_DIR), Ok(()));
    check_eq!(ran("/bin/useradd", &["ana"]), Ok(0));
    check_eq!(ran("/bin/useradd", &["bia"]), Ok(0));
    check_eq!(ran("/bin/useradd", &["ana"]), Ok(1));
    check_eq!(ran("/bin/useradd", &["root"]), Ok(1));
    let file = |name: &str| format!("{AUTH_DIR}/{name}");
    let users = fs::read_to_string(&file("users")).unwrap_or_default();
    check!(users.contains("ana:1000:1000:"), "{}", users);
    check!(users.contains("bia:1001:1001:"), "{}", users);

    let server = Command::new("/bin/authd")
        .arg("--dir")
        .arg(AUTH_DIR)
        .arg("--service")
        .arg(AUTH)
        .arg("--cheap")
        .spawn()
        .expect("authd");
    let until = Instant::now() + Duration::from_secs(10);
    while service::connect(AUTH).is_err() && Instant::now() < until {
        sora_rt::thread::sleep(Duration::from_millis(10));
    }
    // One that connects and says nothing holds nobody up.
    let silent = service::connect(AUTH);
    check_eq!(set("ana", "", "ana-first"), Some(Reply::Changed));
    check_eq!(set("bia", "", "bia-first"), Some(Reply::Changed));
    check_eq!(
        owned(&file("shadow")).map(|(u, _, m)| (u, m)),
        Some((0, 0o600))
    );
    check_eq!(run_as(res, ALICE, "ana_account", Vec::new()).wait(), Ok(0));
    check_eq!(check("ana", "ana-second"), Some(Reply::Done));
    check_eq!(check("ana", "ana-first"), Some(Reply::Denied));
    check_eq!(check("bia", "bia-first"), Some(Reply::Done));
    drop(silent);

    check_eq!(ran("/bin/userdel", &["bia"]), Ok(0));
    check_eq!(ran("/bin/userdel", &["bia"]), Ok(1));
    check_eq!(ran("/bin/userdel", &["ana"]), Ok(1), "the last admin stays");
    for name in ["users", "shadow", "groups"] {
        let text = fs::read_to_string(&file(name)).unwrap_or_default();
        check!(!text.contains("bia"), "{}: {}", name, text);
    }
    check_eq!(server.kill(), Ok(()));
    let _ = server.wait();
    check_eq!(fs::remove_dir_all(AUTH_DIR), Ok(()));
}

const HOME_DATA: &str = "/data/utest-homes";

fn home(p: &str) -> String {
    format!("{HOME_DATA}/{p}")
}

fn useradd(args: &[&str]) -> Result<i64, Error> {
    Command::new("/bin/useradd")
        .arg("--dir")
        .arg(&home("etc"))
        .arg("--data")
        .arg(HOME_DATA)
        .args(args.iter().copied())
        .spawn()?
        .wait()
}

/// The first account takes what was in `home`; a script keeps running; a power cut in the
/// middle is finished later without losing or replacing anything.
fn a_folder_for_each_person() {
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir()) {
        println!("  skipped: no /data");
        return;
    }
    let _ = fs::remove_dir_all(HOME_DATA);
    check_eq!(fs::create_dir_all(&home("home/Documents")), Ok(()));
    check_eq!(fs::write(&home("home/a.txt"), "mine"), Ok(()));
    check_eq!(fs::write(&home("home/Documents/b.txt"), "mine too"), Ok(()));
    check_eq!(fs::write(&home("home/run.sh"), "#!/bin/sh\necho\n"), Ok(()));
    check_eq!(fs::write(&home("loose.sh"), "#!/bin/sh\necho\n"), Ok(()));

    check_eq!(useradd(&["ana"]), Ok(0));
    let mine = |p: &str, mode: u32| {
        check_eq!(owned(&home(p)), Some((1000, 1000, mode)), "{}", p);
    };
    mine("home/ana", 0o700);
    mine("home/ana/a.txt", 0o644);
    mine("home/ana/Documents", 0o755);
    mine("home/ana/Documents/b.txt", 0o644);
    mine("home/ana/run.sh", 0o755);
    check_eq!(fs::exists(&home("home/a.txt")), false);
    check_eq!(owned(&home("loose.sh")), Some((0, 0, 0o755)));
    check_eq!(owned(&home("tmp")), Some((0, 0, 0o1777)));
    check_eq!(fs::exists(&home("etc/moving")), false);

    // The second starts with nothing.
    check_eq!(useradd(&["bia"]), Ok(0));
    check_eq!(owned(&home("home/bia")), Some((1001, 1001, 0o700)));
    check_eq!(fs::read_dir(&home("home/bia")).map(|d| d.count()), Ok(0));

    // Cut short: the note is still there, one file has not moved, and one of the same name
    // was made since.
    check_eq!(fs::write(&home("etc/moving"), "ana"), Ok(()));
    check_eq!(fs::write(&home("home/a.txt"), "left behind"), Ok(()));
    check_eq!(useradd(&["--finish"]), Ok(0));
    let read = |p: &str| fs::read_to_string(&home(p)).unwrap_or_default();
    check_eq!(read("home/ana/a.txt"), "mine");
    check_eq!(read("home/ana/a.txt.1"), "left behind");
    check_eq!(owned(&home("home/bia")), Some((1001, 1001, 0o700)));
    check_eq!(fs::exists(&home("etc/moving")), false);
    check_eq!(fs::remove_dir_all(HOME_DATA), Ok(()));
}

/// Runs as ana (uid 1000).
fn ana_account() {
    let shadow = format!("{AUTH_DIR}/shadow");
    check_eq!(fs::read_to_string(&shadow).map(|_| ()), Err(Error::ACCESS));
    check_eq!(
        set("bia", "bia-first", "stolen-by-ana"),
        Some(Reply::Forbidden)
    );
    check_eq!(set("ana", "wrong", "ana-second"), Some(Reply::Denied));
    // The wrong one makes the next try wait a second.
    check_eq!(set("ana", "ana-first", "ana-second"), Some(Reply::Wait(1)));
    sora_rt::thread::sleep(Duration::from_millis(1100));
    check_eq!(set("ana", "ana-first", "ana-second"), Some(Reply::Changed));
    check_eq!(ran("/bin/useradd", &["eve"]), Ok(1));
}

fn handed() -> SecretKeeper {
    let h = process::take_startup_handle_of_type(obj::RESOURCE).expect("the store's right");
    SecretKeeper::from_handle(h).expect("keeper")
}

/// Runs as alice: she sees none of root's records and keeps one of her own.
fn keeps() {
    let k = handed();
    check_eq!(k.read("utest-mine").map(|_| ()), Err(Error::NOT_FOUND));
    check_eq!(k.write("utest-alices", b"alice's"), Ok(()));
}

/// Runs as bob: alice's record is not there for him, to read or to remove.
fn spies() {
    let k = handed();
    for name in ["utest-mine", "utest-alices"] {
        check_eq!(k.read(name).map(|_| ()), Err(Error::NOT_FOUND), "{}", name);
        check_eq!(k.remove(name), Err(Error::NOT_FOUND), "{}", name);
    }
    // His of the same name is another record.
    check_eq!(k.write("utest-alices", b"bob's"), Ok(()));
    check_eq!(k.remove("utest-alices"), Ok(()));
}

/// Runs as alice again: hers is as she left it.
fn finds() {
    let k = handed();
    let got = k.read("utest-alices").map(|b| b.as_slice().to_vec());
    check_eq!(got, Ok(b"alice's".to_vec()));
    check_eq!(k.remove("utest-alices"), Ok(()));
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
    check!(service::register("auth").is_ok(), "root may");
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
    // Whoever answers as `auth` says which passwords are right.
    check_eq!(service::register("auth").err(), Some(Error::ACCESS));
    check!(service::register("utest.bobs").is_ok());
    let _ = service::connect("utest.users").expect("connect");
}

pub fn child(mode: &str, args: &[&str]) -> i32 {
    match mode {
        "bob" => bob(),
        "alice" => alice(),
        "ana_account" => ana_account(),
        "keeps" => keeps(),
        "spies" => spies(),
        "finds" => finds(),
        "open" => open_processes(args),
        _ => return 2,
    }
    0
}
