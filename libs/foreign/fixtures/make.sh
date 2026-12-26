#!/bin/sh
# Makes the test volumes of sora-foreign with other people's tools, so that the readers are checked
# against real writers: dosfstools and mtools (FAT), e2fsprogs (ext2, ext4), ntfs-3g (NTFS, needs
# root and FUSE). The images are committed compressed; run this only to change them.
#
#   sudo apt install dosfstools mtools e2fsprogs ntfs-3g python3 && sudo ./make.sh
set -eu
export LC_ALL=C.UTF-8 TZ=UTC
cd "$(dirname "$0")"
W=$(mktemp -d)
trap 'umount "$W/m" 2>/dev/null || true; rm -rf "$W"' EXIT

# What every volume holds (tests/common/mod.rs knows it too).
python3 - "$W/tree" <<'PY'
import os, sys
root = sys.argv[1]
def put(path, data):
    path = os.path.join(root, path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
put("readme.txt", b"a test volume\n")
put("Important Documents/note.txt", b"hello from the test volume\n")
put("Important Documents/relat\u00f3rio.txt", "acentua\u00e7\u00e3o: \u00e7\u00e3o\n".encode())
put("data/big.bin", bytes(i % 251 for i in range(300000)))
put("data/empty", b"")
put("a/b/c/d/deep.txt", b"deep\n")
for i in range(300):
    put(f"many/file{i:03}.txt", f"file {i:03}\n".encode())
for d, _, files in os.walk(root, topdown=False):
    for f in files:
        os.utime(os.path.join(d, f), (1767323046, 1767323046))  # 2026-01-02 03:04:06 UTC
    os.utime(d, (1767323046, 1767323046))
PY
python3 -c "import sys; sys.stdout.buffer.write(bytes(i * 7 % 253 for i in range(60000)))" > "$W/frag.bin"

# An image full of noise: what is read from a place nothing was written to shows.
noise() { # name, size in KiB
    head -c "$(($2 * 1024))" /dev/zero | tr '\0' '\252' > "$1"
}

fat() { # name, size in KiB, mkfs.vfat options...
    img=$1.img
    noise "$img" "$2"
    shift 2
    mkfs.vfat --invariant "$@" "$img" >/dev/null
    export MTOOLS_SKIP_CHECK=1
    # Holes first, so that frag.bin is spread over them.
    for i in 0 1 2 3 4 5 6 7 8 9; do
        head -c 5000 /dev/zero > "$W/hole$i"
        mcopy -i "$img" "$W/hole$i" ::
    done
    mdel -i "$img" ::hole0 ::hole2 ::hole4 ::hole6 ::hole8
    mcopy -i "$img" "$W/frag.bin" ::
    mdel -i "$img" ::hole1 ::hole3 ::hole5 ::hole7 ::hole9
    mcopy -s -m -i "$img" "$W/tree/readme.txt" "$W/tree/Important Documents" "$W/tree/data" \
        "$W/tree/a" "$W/tree/many" ::
    fsck.vfat -n "$img" | tail -1
}
fat fat12 1440 -F 12 -n SORAFAT12
fat fat16 16384 -F 16 -s 4 -n SORAFAT16
fat fat32 34816 -F 32 -s 1 -n SORAFAT32
# As disks with sectors of 4 KiB are formatted.
fat fat12-4k 4096 -F 12 -S 4096 -s 1 -n SORAFAT4K
fat fat32-4k 4096 -F 32 -S 4096 -s 1 -n SORA32-4K
# A root folder with a folder first, and then more files of one cluster than a sector of the table
# has numbers.
noise fat16-root.img 20480
mkfs.vfat --invariant -F 16 -s 4 -n SORAROOT fat16-root.img >/dev/null
mcopy -s -m -i fat16-root.img "$W/tree/Important Documents" "$W"/tree/many/* ::
fsck.vfat -n fat16-root.img | tail -1
# One table, as long as can be.
noise fat16-one.img 32900
mkfs.vfat --invariant -F 16 -s 1 -f 1 -n SORAONE fat16-one.img >/dev/null
mcopy -s -m -i fat16-one.img "$W/tree/readme.txt" "$W/tree/Important Documents" ::
fsck.vfat -n fat16-one.img | tail -1

export E2FSPROGS_FAKE_TIME=1767323046
E="$W/ext"
cp -a "$W/tree" "$E"
mkdir "$E/links"
ln -s ../readme.txt "$E/links/file"
ln -s "../Important Documents" "$E/links/folder"
ln -s /data/big.bin "$E/links/absolute"
ln -s loop "$E/links/loop"
ln -s . "$E/links/self"
ln -s nothing "$E/links/broken"
# One that takes a block, and more than a sector of it; and one that starts at the root, but not
# where it is.
ln -s "$(printf './%.0s' $(seq 340))../data/big.bin" "$E/links/long"
ln -s /../readme.txt "$E/a/b/c/d/up"
mkfifo "$E/fifo"
echo "locked" > "$E/encrypted"
# A folder of several blocks: xtask damages it on one of its disks.
mkdir "$E/photos" "$E/names"
for i in $(seq -w 0 149); do echo "photo $i" > "$E/photos/photo$i.jpg"; done
cp -a "$W/tree" "$W/small"
# Data every other 16 KiB: more extents than an inode holds, so an extent tree; every other 4 KiB
# (1 KiB): more than one of its nodes holds (than two levels of them); and a hole past what double
# indirect blocks reach with 1 KiB blocks (64 MiB).
python3 - "$E" "$W/small" <<'PY'
import os, struct, sys
for root, piece in [(sys.argv[1], 4096), (sys.argv[2], 1024)]:
    with open(root + "/data/pieces.bin", "wb") as f:
        for k in range(700):
            f.seek(k * 2 * piece)
            f.write(struct.pack("<I", k) * (piece // 4))
with open(sys.argv[1] + "/data/holes.bin", "wb") as f:
    for i in range(40):
        f.seek(i * 32768)
        f.write(bytes([i + 1]) * 16384)
with open(sys.argv[1] + "/data/far.bin", "wb") as f:
    f.seek(70 << 20)
    f.write(b"far away\n")
# A name in Latin-1, as systems of the time of ext3 wrote them, and a link to it.
links = os.fsencode(sys.argv[1]) + b"/links"
with open(links + b"/caf\xe9.txt", "wb") as f:
    f.write(b"old name\n")
os.symlink(b"caf\xe9.txt", links + b"/old")
# Names that would look the same: in UTF-8 and in Latin-1, and with characters that do not show.
names = os.fsencode(sys.argv[1]) + b"/names/"
for name, data in [(b"caf\xc3\xa9.txt", b"in UTF-8\n"), (b"caf\xe9.txt", b"in Latin-1\n"),
                   (b"nota\x01.txt", b"one\n"), (b"nota\x02.txt", b"two\n")]:
    with open(names + name, "wb") as f:
        f.write(data)
os.symlink(b"caf\xc3\xa9.txt", names + b"new")
os.symlink(b"caf\xe9.txt", names + b"old")
os.symlink(b"nota\x02.txt", names + b"two")
PY
find "$E" "$W/small" -newermt 2026-01-03 -exec touch -h -d @1767323046 {} +
touch -d @1767323046 "$E" "$E/data" "$E/links" "$E/photos" "$E/names" "$E/a/b/c/d" "$W/small/data"
noise ext4.img 12288
noise ext4-1k.img 10240
noise ext4-groups.img 12288
noise ext2.img 6144
noise ext2-old.img 2048
mke2fs -q -t ext4 -b 4096 -I 256 -L SORAEXT4 -U 50524153-4f45-5854-3400-000000000001 \
    -E hash_seed=50524153-4f45-5854-3400-000000000002,root_owner=0:0,nodiscard,lazy_itable_init=0 -d "$E" ext4.img 2>/dev/null
# Large directories get a hash tree, as on a disk in use.
e2fsck -fyD ext4.img >/dev/null 2>&1 || true
mke2fs -q -t ext2 -b 1024 -L SORAEXT2 -U 50524153-4f45-5854-3200-000000000001 \
    -E root_owner=0:0,nodiscard,lazy_itable_init=0 -d "$E" ext2.img 2>/dev/null
# As the first Linux systems made them: no features, not even the kind of a file in its folder.
mke2fs -q -t ext2 -r 0 -O none -b 1024 -N 512 -L SORAOLD -U 50524153-4f45-5854-3000-000000000001 \
    -E root_owner=0:0,nodiscard,lazy_itable_init=0 -d "$W/tree" ext2-old.img 2>/dev/null
# Small blocks, given out by the dozen.
mke2fs -q -t ext4 -O bigalloc,^64bit -b 1024 -C 16384 -N 512 -L SORAEXT4K \
    -U 50524153-4f45-5854-3400-000000000003 \
    -E hash_seed=50524153-4f45-5854-3400-000000000004,root_owner=0:0,nodiscard,lazy_itable_init=0 \
    -d "$W/small" ext4-1k.img 2>/dev/null
# Files in several groups, whose descriptors have no checksums; inodes as small as the oldest.
mke2fs -q -t ext4 -O ^metadata_csum -I 128 -b 1024 -g 2048 -N 512 -L SORAGROUPS \
    -U 50524153-4f45-5854-3400-000000000005 \
    -E hash_seed=50524153-4f45-5854-3400-000000000006,root_owner=0:0,nodiscard,lazy_itable_init=0 \
    -d "$W/tree" ext4-groups.img 2>/dev/null
# Blocks of a hole that are allocated but were never written.
debugfs -w -R "fallocate /data/holes.bin 4 6" ext4.img 2>/dev/null
e2fsck -fn ext4.img 2>/dev/null | tail -1
e2fsck -fn ext4-1k.img 2>/dev/null | tail -1
e2fsck -fn ext4-groups.img 2>/dev/null | tail -1
e2fsck -fn ext2.img 2>/dev/null | tail -1
e2fsck -fn ext2-old.img 2>/dev/null | tail -1
# As an encrypted file is marked (there is no key to make a real one).
debugfs -w -R "set_inode_field /encrypted flags 0x80800" ext4.img 2>/dev/null

noise ntfs.img 12288
mkntfs -q -F -f -c 4096 -L SORANTFS ntfs.img >/dev/null 2>&1
mkdir "$W/m"
ntfs-3g -o compression,streams_interface=xattr ntfs.img "$W/m"
python3 - "$W" <<'PY'
import os, shutil, struct, sys
w = sys.argv[1]
m = w + "/m"
stamp = (1767323046, 1767323046)
def put(path, data):
    with open(m + "/" + path, "wb") as f:
        f.write(data)
shutil.copytree(w + "/tree", m, dirs_exist_ok=True)
# Two files grown in turns: neither is contiguous.
frag = open(w + "/frag.bin", "rb").read()
a, b = open(m + "/frag.bin", "wb", 0), open(m + "/other.bin", "wb", 0)
for i in range(0, len(frag), 4096):
    a.write(frag[i:i + 4096]); os.fsync(a.fileno())
    b.write(b"\xee" * 4096); os.fsync(b.fileno())
a.close(); b.close()
# Every other cluster a hole: so many pieces that one record cannot say where they are.
with open(m + "/data/pieces.bin", "wb", 0) as f:
    for k in range(700):
        f.seek(k * 8192)
        f.write(struct.pack("<I", k) * 1024)
# Second streams, as browsers give to what they fetch: of a file that takes several records too.
for path in ["readme.txt", "data/pieces.bin"]:
    os.setxattr(m + "/" + path, "user.Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=3\r\n")
with open(m + "/data/sparse.bin", "wb") as f:
    f.seek(1 << 20)
    f.write(b"after the hole\n")
# Compressed: a unit that compresses, one that does not, one of zeros.
os.mkdir(m + "/packed")
attr = int.from_bytes(os.getxattr(m + "/packed", "system.ntfs_attrib"), "little")
os.setxattr(m + "/packed", "system.ntfs_attrib", (attr | 0x800).to_bytes(4, "little"))
noise, x = bytearray(), 12345
for _ in range(65536):
    x = (x * 1103515245 + 12345) & 0x7FFFFFFF
    noise.append(x >> 16 & 0xFF)
put("packed/mixed.bin", b"the same line again and again\n" * 2184 + b"\0" * 16 + bytes(noise)
    + b"\0" * 65536 + b"the end\n")
# A part of a unit that does not compress is kept as it is.
line = b"compresses well\n"
put("packed/partly.bin", line * 1280 + bytes(noise[:20000]) + line * 1000)
# 31 names of one file: they do not fit its record, so it gets an attribute list.
os.mkdir(m + "/names")
put("names/original.txt", b"many names\n")
for i in range(1, 31):
    os.link(m + "/names/original.txt", f"{m}/names/a rather long name, number {i:02}, to fill the record.txt")
# Names at the limits: 255 UTF-16 units; three bytes each in UTF-8 (more than the 255 bytes of ours).
put("n" * 251 + ".txt", b"long\n")
put("\u65e5\u672c\u8a9e" * 40 + ".txt", b"japanese\n")
# Reparse points: a symbolic link, a junction, and files whose data is not where it seems.
def reparse(path, tag, data=b""):
    os.setxattr(m + "/" + path, "system.ntfs_reparse_data", struct.pack("<IHH", tag, len(data), 0) + data)
def names(sub, show, flags=None):
    s, p = sub.encode("utf-16-le"), show.encode("utf-16-le")
    head = struct.pack("<HHHH", 0, len(s), len(s) + 2, len(p))
    return head + (struct.pack("<I", flags) if flags is not None else b"") + s + b"\0\0" + p + b"\0\0"
os.mkdir(m + "/junction")
reparse("junction", 0xA0000003, names("\\??\\C:\\data", "C:\\data"))
put("symlink", b"")
reparse("symlink", 0xA000000C, names("readme.txt", "readme.txt", 1))
put("compact.exe", b"\0" * 5000)
reparse("compact.exe", 0x80000017, struct.pack("<IIII", 1, 2, 1, 0))
put("cloud here.txt", b"kept on this disk too\n")
reparse("cloud here.txt", 0x9000301A, b"cloud")
put("cloud.txt", b"")
os.truncate(m + "/cloud.txt", 5000)  # nothing but a hole
reparse("cloud.txt", 0x9000301A, b"cloud")
put("offline.txt", b"\0" * 5000)
reparse("offline.txt", 0x9000301A, b"cloud")
attr = int.from_bytes(os.getxattr(m + "/offline.txt", "system.ntfs_attrib"), "little")
os.setxattr(m + "/offline.txt", "system.ntfs_attrib", (attr | 0x1000).to_bytes(4, "little"))
put("dedup.bin", b"\0" * 5000)
reparse("dedup.bin", 0x80000013, b"dedup")
put("archived.dat", b"\0" * 5000)
reparse("archived.dat", 0x80000006, b"on a tape")
# Names that differ only in case, as Linux tools leave them.
put("Case.txt", b"upper\n")
put("case.txt", b"lower\n")
# Names that would look the same: characters that do not show, and half a surrogate pair.
os.mkdir(m + "/odd")
for name, data in [(b"nota\x01.txt", b"one\n"), (b"nota\x02.txt", b"two\n"),
                   (b"half\xed\xa0\x80", b"high\n"), (b"half\xed\xb0\x80", b"low\n")]:
    with open(os.fsencode(m) + b"/odd/" + name, "wb") as f:
        f.write(data)
# A second, short name, as Windows gives to every long one.
put("a long name, with a short one too.txt", b"two names\n")
os.setxattr(m + "/a long name, with a short one too.txt", "system.ntfs_dos_name", b"ALONGN~1.TXT")
# A folder that was larger: what was deleted is still in the unused parts of its index.
os.mkdir(m + "/shrunk")
for i in range(200):
    put(f"shrunk/gone{i:03}.txt" if i % 20 else f"shrunk/kept{i:03}.txt", b"kept\n")
for i in range(200):
    if i % 20:
        os.remove(f"{m}/shrunk/gone{i:03}.txt")
# Made a day before it was changed (in 100 ns from 1601).
made = (1767323046 - 86400 + 11644473600) * 10**7
os.setxattr(m + "/readme.txt", "system.ntfs_crtime", made.to_bytes(8, "little"))
for d, dirs, files in os.walk(m, topdown=False):
    for f in files:
        if not f.endswith(("compact.exe", "cloud.txt", "here.txt", "offline.txt", "dedup.bin", "archived.dat")):
            os.utime(os.path.join(d, f), stamp)  # ntfs-3g does not open those
PY
sync
umount "$W/m"
ntfsfix -n ntfs.img | tail -1
ntfsinfo -m ntfs.img | grep -i "free clusters"

gzip -9 -n -f fat12.img fat16.img fat32.img fat12-4k.img fat32-4k.img fat16-root.img \
    fat16-one.img ext4.img ext4-1k.img ext4-groups.img ext2.img ext2-old.img ntfs.img
ls -l *.img.gz
