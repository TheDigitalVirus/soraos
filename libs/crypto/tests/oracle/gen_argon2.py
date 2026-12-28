#!/usr/bin/env python3
"""Argon2id and BLAKE2b answers for tests/argon2.rs, from implementations independent of this
library: the reference C code of Argon2 (pip package `argon2-cffi`) and CPython's hashlib.

    python3 -I gen_argon2.py OUT [SEED]

Lines: `a MEMORY_KIB PASSES LANES PASSWORD SALT SECRET AD TAG` and `b MESSAGE DIGEST` (hex, `-` for empty).
"""

import hashlib
import random
import sys

from argon2.low_level import ARGON2_VERSION, Type, core, ffi

assert ARGON2_VERSION == 0x13


def argon2id(m, t, p, password, salt, secret, ad, n):
    out = ffi.new("uint8_t[]", n)
    keep = [ffi.new("uint8_t[]", x) for x in (password, salt, secret, ad)]
    c = ffi.new("argon2_context *", dict(
        version=ARGON2_VERSION, out=out, outlen=n,
        pwd=keep[0], pwdlen=len(password), salt=keep[1], saltlen=len(salt),
        secret=keep[2] if secret else ffi.NULL, secretlen=len(secret),
        ad=keep[3] if ad else ffi.NULL, adlen=len(ad),
        t_cost=t, m_cost=m, lanes=p, threads=1,
        allocate_cbk=ffi.NULL, free_cbk=ffi.NULL, flags=0))
    assert core(c, Type.ID.value) == 0
    return bytes(ffi.buffer(out, n))


def hx(b):
    return b.hex() or "-"


# RFC 9106 section 5.3 first: the oracle has to know it too.
rfc = argon2id(32, 3, 4, b"\1" * 32, b"\2" * 16, b"\3" * 8, b"\4" * 12, 32)
assert rfc.hex() == "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"

rng = random.Random(int(sys.argv[2]) if len(sys.argv) > 2 else 2026)
cases = [(8, 1, 1), (9, 1, 1), (11, 2, 1), (12, 1, 1), (64, 1, 1), (64, 2, 1), (64, 5, 1), (16, 1, 2),
         (31, 3, 2), (24, 2, 3), (100, 3, 4), (255, 1, 1), (256, 2, 1), (1000, 2, 1), (1024, 1, 8),
         # More than 128 blocks in a segment: a second block of addresses.
         (4096, 2, 1), (2100, 1, 2), (19456, 2, 1)]
cases += [(rng.randint(8, 300), rng.randint(1, 4), 1) for _ in range(20)]
cases += [(p * rng.randint(8, 60), rng.randint(1, 3), p) for p in range(2, 9) for _ in range(3)]
with open(sys.argv[1], "w") as f:
    for i, (m, t, p) in enumerate(cases):
        n = [32, 4, 64, 65, 16, 96, 97, 128, 200, 33][i % 10]
        args = [rng.randbytes(k) for k in
                (rng.choice([0, 1, 8, 40, 128, 300]), rng.choice([8, 16, 33]),
                 rng.choice([0, 0, 8, 32]), rng.choice([0, 0, 12, 150]))]
        f.write(f"a {m} {t} {p} {' '.join(map(hx, args))} {argon2id(m, t, p, *args, n).hex()}\n")
    for n in list(range(1, 65)) + [64] * 40:
        msg = rng.randbytes(rng.choice([0, 1, 127, 128, 129, 255, 256, 257, 1024, rng.randint(0, 2000)]))
        f.write(f"b {hx(msg)} {hashlib.blake2b(msg, digest_size=n).hexdigest()}\n")
