#!/usr/bin/env python3
"""Asks the running system's chmod what each spec makes of each mode; writes chmod.txt.

Run: python3 libs/users/tests/chmod.py  (Linux, GNU chmod)."""
import os, pathlib, stat, subprocess, tempfile

WHO = ["", "u", "g", "o", "a", "ug", "go"]
OPS = ["+", "-", "="]
PERMS = ["", "r", "w", "x", "rw", "rx", "rwx", "X", "rX", "t", "xt"]
EXTRA = ["755", "0644", "7", "1777", "0", "600", "u=rw,go=r", "u+x,g-w", "a=,u=rwX", "go=,+t", "u=rwx,g=rx,o=",
         "=r,u+w", "+r+w", "u+r-w=x"]
STARTS = [0o000, 0o644, 0o755, 0o777, 0o1777, 0o700, 0o111, 0o004]

def main():
    os.umask(0)
    out = ["# kind start spec result: what GNU chmod did"]
    specs = [w + o + p for w in WHO for o in OPS for p in PERMS] + EXTRA
    with tempfile.TemporaryDirectory() as d:
        for kind in ("f", "d"):
            path = pathlib.Path(d, kind)
            path.mkdir() if kind == "d" else path.touch()
            for start in STARTS:
                for spec in specs:
                    os.chmod(path, start)
                    subprocess.run(["chmod", "--", spec, path], check=True)
                    out.append(f"{kind} {start:o} {spec} {stat.S_IMODE(os.stat(path).st_mode):o}")
            os.chmod(path, 0o700)
    pathlib.Path(__file__).with_name("chmod.txt").write_text("\n".join(out) + "\n")

if __name__ == "__main__":
    main()
