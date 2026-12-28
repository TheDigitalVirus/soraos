#!/usr/bin/env python3
"""What a running Linux allows, for tests/linux.rs. As root, in a directory of a normal file system:

    sudo python3 -I linux.py > linux.txt

Files of user 1000 and group 100 are tried by five others; the numbers are in `WHO`, also in the test.

`mode KIND WHO` and a line of 512 octal digits: for each mode, the accesses (4 read, 2 write, 1 execute)
that access(2) grants one by one, and `both`, 512 hex digits: which of r|w, r|x, w|x, r|w|x it grants.
`remove DIRMODE DIROWNER FILEOWNER WHO RESULT`, `chown WHO UID GID RESULT` and `chmod WHO RESULT`: the
calls themselves, 1 for done and 0 for refused.
"""

import os
import subprocess
import tempfile

# name: uid, gid, other groups
WHO = {
    "root": (0, 0, []),
    "owner": (1000, 1000, []),
    "owner-in-group": (1000, 100, [7]),
    "group": (1001, 100, []),
    "other-group": (1001, 1001, [5, 100, 300]),
    "other": (1002, 1002, [5, 99, 101]),
}
OWNER, GROUP = 1000, 100


def as_(who, f):
    uid, gid, groups = WHO[who]
    os.setgroups(groups)
    os.setegid(gid)
    os.seteuid(uid)
    try:
        return f()
    finally:
        os.seteuid(0)
        os.setegid(0)
        os.setgroups([])


def done(f, *args):
    try:
        f(*args)
        return 1
    except PermissionError:
        return 0


os.umask(0)
with tempfile.TemporaryDirectory(dir=".") as top:
    os.chmod(top, 0o755)
    print("# Linux", os.uname().release.split("-")[0], "on",
          subprocess.run(["stat", "-f", "-c", "%T", top], capture_output=True, text=True).stdout.strip())
    f, d = top + "/f", top + "/d"
    open(f, "w").close()
    os.mkdir(d)
    for kind, path in (("file", f), ("dir", d)):
        os.chown(path, OWNER, GROUP)
        for who in WHO:
            one, both = "", ""
            for mode in range(512):
                os.chmod(path, mode)

                def look():
                    can = lambda a: os.access(path, a, effective_ids=True)
                    return (sum(a for a in (4, 2, 1) if can(a)),
                            sum(1 << i for i, a in enumerate((6, 5, 3, 7)) if can(a)))
                a, b = as_(who, look)
                one += "%o" % a
                both += "%x" % b
            print("mode", kind, who, one, both)
    os.chmod(d, 0o777)
    for mode in (0o777, 0o1777, 0o1770, 0o1775, 0o755, 0o1733, 0o722):
        for dirowner in (0, 1000, 1001):
            for owner in (0, 1000, 1001, 1002):
                for who in WHO:
                    os.chown(d, dirowner, GROUP)
                    os.chmod(d, mode)
                    p = d + "/x"
                    open(p, "w").close()
                    os.chown(p, owner, 0)
                    os.chmod(p, 0)
                    print("remove %o" % mode, dirowner, owner, who, as_(who, lambda: done(os.unlink, p)))
                    if os.path.exists(p):
                        os.unlink(p)
    for who in WHO:
        for uid in (0, 1000, 1001):
            for gid in (0, 100, 300, 7, 1000, 1001):
                os.chown(f, OWNER, GROUP)
                print("chown", who, uid, gid, as_(who, lambda: done(os.chown, f, uid, gid)))
        os.chown(f, OWNER, GROUP)
        print("chmod", who, as_(who, lambda: done(os.chmod, f, 0o600)))
