//! Modes in use: `x` to start a program, the shell's `chmod`, `chown`, `id` and `ls -l`, and
//! the programs that save a file keeping whose it is and its mode.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_rt::process::Command;
use sora_rt::session::capture;
use sora_rt::time::{Duration, Instant};
use sora_rt::{Error, fs, println};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "modes::x_to_run",
        f: x_to_run,
    },
    Test {
        name: "modes::shell_commands",
        f: shell_commands,
    },
    Test {
        name: "modes::saving_keeps_them",
        f: saving_keeps_them,
    },
];

const BASE: &str = "/data/utest-modes";

/// An empty folder to work in; `false` without a data volume.
fn prepare() -> bool {
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir()) {
        println!("  skipped: no /data");
        return false;
    }
    let _ = fs::remove_dir_all(BASE);
    check_eq!(fs::create_dir(BASE), Ok(()));
    true
}

/// `sh -c script` in the test folder: exit code and everything it wrote.
fn sh(script: &str) -> (i64, String) {
    let cmd = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .current_dir(BASE);
    let c = capture(
        cmd,
        b"",
        64 * 1024,
        Some(Instant::after(Duration::from_secs(30))),
    )
    .expect("run sh");
    (c.code, String::from_utf8_lossy(&c.output).into_owned())
}

/// The script runs and says nothing wrong.
fn ok(script: &str) -> String {
    let (code, out) = sh(script);
    check!(code == 0, "`{}` gave {}: {}", script, code, out);
    out
}

fn owned(name: &str) -> (u32, u32, u32) {
    let m = fs::metadata(&format!("{BASE}/{name}")).expect(name);
    (m.uid, m.gid, m.mode)
}

fn x_to_run() {
    if !prepare() {
        return;
    }
    // The system image: programs may be run, data may not.
    check_eq!(fs::metadata("/bin/true").map(|m| m.mode), Ok(0o555));
    check_eq!(fs::metadata("/etc/apps.conf").map(|m| m.mode), Ok(0o444));

    let prog = format!("{BASE}/true");
    check_eq!(
        fs::write(&prog, fs::read("/bin/true").expect("read")),
        Ok(())
    );
    let run = || Command::new(&prog).spawn().map(|p| p.wait());
    check_eq!(run().map(|_| ()), Err(Error::ACCESS), "root too needs an x");
    check_eq!(fs::chmod(&prog, 0o700), Ok(()));
    check_eq!(run(), Ok(Ok(0)));

    check_eq!(
        fs::write(&format!("{BASE}/s.sh"), "#!/bin/sh\necho ran\n"),
        Ok(())
    );
    let (code, out) = sh("./s.sh");
    check!(
        code == 126 && out.contains("permission denied"),
        "{}: {}",
        code,
        out
    );
    check_eq!(ok("sh s.sh"), "ran\n");
    check_eq!(ok("chmod +x s.sh && ./s.sh"), "ran\n");
    check_eq!(fs::remove_dir_all(BASE), Ok(()));
}

fn shell_commands() {
    if !prepare() {
        return;
    }
    let out = ok("touch f && chmod 600 f && chmod u+x,g=r f && ls -l f");
    check!(out.starts_with("-rwxr----- "), "{}", out);
    check_eq!(owned("f"), (0, 0, 0o740));
    let (code, out) = sh("chmod u+s f");
    check!(
        code == 1 && out.contains("set-user-ID"),
        "{}: {}",
        code,
        out
    );
    let (code, _) = sh("chmod u+q f");
    check_eq!(code, 1);

    ok("chown 1000:100 f");
    check_eq!(owned("f"), (1000, 100, 0o740));
    ok("chgrp admin f");
    check_eq!(owned("f"), (1000, 10, 0o740));
    ok("chown root f && chgrp 0 f");
    check_eq!(owned("f"), (0, 0, 0o740));
    let (code, out) = sh("chown nobody-here f");
    check!(
        code == 1 && out.contains("nobody-here"),
        "{}: {}",
        code,
        out
    );
    check_eq!(ok("id"), "uid=0(root) gid=0(root)\n");

    let out = ok("mkdir t t/u && touch t/u/g && chmod -R -v go= t");
    for name in ["t", "t/u", "t/u/g"] {
        check!(out.lines().any(|l| l.ends_with(name)), "{}: {}", name, out);
    }
    check_eq!(owned("t/u/g"), (0, 0, 0o600));
    check_eq!(owned("t"), (0, 0, 0o700));
    // A listing has the owner and mode of each name.
    let out = ok("chown 1000:100 t/u/g && ls -l t/u");
    check!(
        out.starts_with("-rw------- ") && out.contains("1000") && out.contains("100"),
        "{}",
        out
    );
    let entries: Vec<(u32, u32, u32)> = fs::read_dir(&format!("{BASE}/t/u"))
        .expect("list")
        .map(|e| e.map(|e| (e.uid, e.gid, e.mode)).expect("entry"))
        .collect();
    check_eq!(entries, [(1000, 100, 0o600)]);

    ok("test -r f && test -w f && test -x f && ! test -x t/u/g && test -x t");
    check_eq!(fs::remove_dir_all(BASE), Ok(()));
}

fn saving_keeps_them() {
    if !prepare() {
        return;
    }
    let want = (1000, 100, 0o640);
    ok("echo aaa > f && chown 1000:100 f && chmod 640 f && cp f first");
    for (what, script) in [
        ("sed -i", "sed -i s/aaa/bbb/ f"),
        (
            "patch",
            "cp f old && echo ccc > new && diff -u old new > p; patch -i p f",
        ),
        ("cp over it", "echo ddd > other && cp other f"),
        ("gzip and back", "gzip f && gunzip f.gz"),
        ("append", "echo eee >> f"),
    ] {
        ok(script);
        check_eq!(owned("f"), want, "after {}", what);
    }
    // A new copy takes the mode of what it copies.
    ok("chmod 750 f && cp f copy");
    check_eq!(owned("copy"), (0, 0, 0o750));
    // So do the folders of a copied tree.
    ok("mkdir d && touch d/g && chmod 700 d && chmod 500 d/g && cp -r d d2");
    check_eq!(owned("d2"), (0, 0, 0o700));
    check_eq!(owned("d2/g"), (0, 0, 0o500));
    // And those of an archive.
    ok("tar -cf d.tar d && rm -r d && tar -xf d.tar");
    check_eq!(owned("d"), (0, 0, 0o700));
    check_eq!(owned("d/g"), (0, 0, 0o500));
    // An archive carries the mode (not the owner).
    ok("tar -cf a.tar f && rm f && tar -xf a.tar");
    check_eq!(owned("f"), (0, 0, 0o750));
    check_eq!(fs::remove_dir_all(BASE), Ok(()));
}
