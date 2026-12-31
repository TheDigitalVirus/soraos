# SORAOS (base: vibeOS)

> **Estado (P0, dez/2026):** esta árvore é o seed do vibeOS (MIT, DimitriFourny) com os crates renomeados `vibe-*` → `sora-*`. A direção do projeto é o plano v5 (`claude/SORAOS_plano_v5.md` no Projeto; ADR-046 a 048 em `docs/adr/`): nativo, x86_64 + aarch64. Os nomes `vibeOS`/`vibefs` em textos e strings ainda são do vibeOS; a troca de nome do produto vem numa fase própria. As regras 1 e 2 abaixo foram relaxadas pelo ADR-047. O estado anterior (x86_64 + WASM) está na tag `legacy-wasm-x86`.

A from-scratch operating system for **arm64**, written in **Rust**, booted with **QEMU** (`virt` machine).
It has a graphical UI. It must stay **light and fast**: today it is a fun project, tomorrow it may be the
base of other projects, so the foundations have to be clean.

This file is the contract every contributor (human or agent) works from. If code and this file disagree,
fix one of them in the same change.

## Hard rules

1. **Third-party crates only by ADR (ADR-047).** The default is still zero: kernel, libraries, userland and `xtask` depend only on `core`, `alloc` (and `std` for host-side tools/tests). A crate enters only when reimplementing it is large and hard, it is maintained, `no_std` where it runs in the OS, fits the size/RAM budget, is version-pinned and listed in its own ADR. Approved: `ovmf-prebuilt` (xtask only). Rejected: `bootloader`/`bootloader_api` (SORAOS writes its own `BOOTX64.EFI`), `smoltcp` (`sora-net` stays).
2. **Stable Rust by default (ADR-047).** Nightly or `build-std` only where a target or crate requires it, with an ADR. Toolchain is pinned in `rust-toolchain.toml`.
3. **Light and fast.** Prefer simple data structures and few allocations. No busy-waiting: idle CPUs sleep
   in `wfi`. No polling loops for I/O: everything is interrupt/event driven. Boot to desktop target: < 1 s,
   the boot animation's 2 s apart (measure with `nosplash`).
4. **`unsafe` is confined and justified.** Every `unsafe` block has a `// SAFETY:` comment. Wrap raw
   hardware/pointer access behind small safe APIs; the rest of the code stays safe.
5. **SMP-ready from day one.** All shared kernel state is behind locks or per-CPU. No `static mut`.
6. **Everything is verified in QEMU.** A change is not done until `cargo xtask test` passes.
7. **Stay inside the directories you were assigned.** Shared files (root `Cargo.toml`, this file,
   `libs/abi`) change only when your brief says so.

## Layout

```
kernel/        sora-kernel   the kernel (target aarch64-unknown-none-softfloat, no FP in kernel)
boot/efi/      sora-efi      UEFI loader BOOTAA64.EFI (target aarch64-unknown-uefi) + its pure, host-tested
                             half (device-tree patching, memory map -> reservations, placement)
libs/abi/      sora-abi      kernel<->user ABI: syscall numbers, error codes, shared structs (no_std)
libs/gfx/      sora-gfx      2D graphics: surfaces, blitting, shapes, TrueType text (no_std + alloc, host-testable)
libs/ui/       sora-ui       widget toolkit on top of sora-gfx (retained tree, typed messages; themes "azul-noite" (dark, default) and "alvorada" (light))
libs/proto/    sora-proto    client <-> compositor wire protocol (no deps)
libs/wm/       sora-wm       compositor engine + desktop shell as a pure library (host-testable)
libs/term/     sora-term     terminal emulator core: VT parser, screen model, renderer (host-testable)
libs/splash/   sora-splash   the boot animation's first part as pixels (pure, whole numbers, host-tested): the kernel plays it
libs/intro/    sora-intro    the boot animation's second part, on sora-gfx (pure library): the compositor plays it, 2 s
libs/fs/       sora-fs       persistent copy-on-write filesystem (pure library, linked into the kernel and xtask)
libs/foreign/  sora-foreign  reading the disks of other systems: GPT and MBR tables, FAT12/16/32, ext2/3/4, NTFS
                             (pure library; no unsafe, and lints refuse unchecked indexing and arithmetic)
libs/wifi/     sora-wifi     joining a WiFi network (pure library; only its beacon reading and scan list are used
                             yet): beacons, the list of networks heard, open and
                             WPA2-Personal (CCMP) association, the 4-way and group handshakes, data frames as
                             Ethernet; the chip encrypts. No WPA3, TKIP, 802.1X, 802.11n or roaming.
                             `tests/capture.rs` (ignored) checks it against a capture of a real access point
libs/mt7601u/  sora-mt7601u  MediaTek MT7601U USB WiFi (pure library; a scripted chip in its tests): wake, firmware
                             upload, address from the eFUSE, the radio and the frames it receives; nothing is sent yet (ADR-056)
libs/r8168/    sora-r8168    Realtek RTL8111H Ethernet: registers, start-up and rings (pure library; a scripted chip
                             in its tests, QEMU has none)
libs/fdt/      sora-fdt      device tree reader (the kernel's) + editable tree/writer (the loader's), host-tested
libs/net/      sora-net      IPv4 network stack: Ethernet, ARP, IPv4, ICMP, UDP, TCP, DHCP, loopback (pure library,
                             linked into the kernel; time, frames and randomness fed in)
libs/http/     sora-http     network wire formats for userspace: URLs, DNS messages, HTTP/1.1 client (pull and
                             push), server-sent events (pure library)
libs/json/     sora-json     strict JSON (RFC 8259) parser and serializer (pure library)
libs/html/     sora-html     reading web pages (pure library): a tolerant HTML tokenizer, text extraction (title,
                             headings, lists, tables, `text [n]` links, main content), encodings (UTF-8,
                             windows-1252, UTF-16), strict request URLs and links (IDN as punycode), the address
                             rules and the untrusted-data frame of the agent's `fetch`
libs/agent/    sora-agent    the agent's core: provider wire formats (Anthropic Messages, DeepSeek Chat Completions),
                             the loop as a state machine, tools, sessions, agent.conf (pure library; also the
                             scripted fake model the tests use)
libs/crypto/   sora-crypto   cryptography (pure, no_std, no alloc): SHA-2 (and SHA-1, PBKDF2 and the AES key wrap, for WPA2 only), BLAKE2b and Argon2id (passwords), HMAC, HKDF, ChaCha20, Poly1305,
                             ChaCha20-Poly1305, AES-128/256-GCM (bitsliced, constant time), X25519, Ed25519,
                             verify-only ECDSA P-256/P-384 and RSA PKCS#1 v1.5/PSS, constant-time helpers,
                             zeroization, and the ChaCha20 fast-key-erasure `Csprng` the kernel uses; vectors in
                             libs/crypto/tests/vectors
libs/users/    sora-users    users and permissions (pure, no alloc; ADR-058): owners, modes without setuid, credentials that never
                             change, the rules (Linux's: tests/linux.txt is what a real one answered), stored passwords.
                             The kernel checks files by it (see Users); everything still runs as root
libs/tls/      sora-tls      TLS 1.3 client (pure library): the RFC 8446 state machine, record layer, key schedule,
                             X.509 path validation and host names, the root store format
libs/ssh/      sora-ssh      SSH-2 server protocol (pure library): version exchange, binary packets, curve25519
                             key exchange and re-keys (strict KEX), public-key authentication, session channels,
                             `authorized_keys` (and its editing, `authorized`), host key file, sshd.conf (and its
                             rewrite, `conf::edit`); feature `client`: a client half for tests
libs/flate/    sora-flate    DEFLATE (RFC 1951) inflate/deflate, gzip (RFC 1952), zlib (RFC 1950), CRC-32, Adler-32:
                             streaming with fixed memory, levels 0..9 (pure library; for HTTP Content-Encoding, PNG)
libs/png/      sora-png      PNG pictures, read row by row (pure library, from RustPi)
libs/jpeg/     sora-jpeg     JPEG pictures, baseline and progressive, read row by row (pure library; the same pixels as
                             libjpeg's `djpeg`)
libs/wallpaper/ sora-wallpaper  the built-in wallpapers, drawn by code for any size in a light and a dark version, and
                             pictures scaled to cover the screen (pure library)
libs/sound/    sora-sound    the parts of sound that need no hardware: mixing the programs' streams, the clock of what
                             is heard, HD Audio codecs (pure library, whole numbers only, linked into the kernel)
libs/audio/    sora-audio    sound files as frames, read as they are needed: WAV, FLAC, MP3, AAC-LC; and at another
                             rate (pure library)
libs/mp4/      sora-mp4      MP4 files: tracks, samples and their times, AAC's configuration (pure library)
libs/h264/     sora-h264     H.264 decoder: Baseline, Main and High, 8 bits, 4:2:0, not interlaced (pure library; the
                             same pictures as ffmpeg's, to the last bit)
libs/film/     sora-film     the pictures of an MP4 file in the order and at the time they are shown, from any place on;
                             leaves out what comes too late (pure library)
libs/archive/  sora-archive  tar (ustar, pax, GNU long names) read/write, zip read (zip64), safe member paths
                             (pure library; the I/O and extraction rules are /bin/tar's and /bin/unzip's)
libs/text/     sora-text     text processing (pure library): linear-time regular expressions (Pike VM; POSIX ERE/BRE
                             plus `\d \w \s \b`), diff (Myers, bounded work), unified-patch parsing and applying (path
                             checks), sed's parser and executor, tr, sort keys and field lists, a line reader
libs/rt/       sora-rt       userspace runtime: entry point, syscalls, RAII handles, allocator, threads,
                             std-like sockets and the DNS resolver (`net`), TLS streams and the trust store
                             (`tls`), command-line plumbing (`cli`),
                             working directory and variables (`env`), terminal sessions and `capture`
                             (`session`), the line editor (`lineedit`), service control with init
                             (`initctl`: client, sshd's reporter, and the manager init runs)
libs/media/    sora-media    playing files: `Track` (a sound file on its way to a stream, pumped by its program's own
                             loop, no thread), `Video` (pictures decoded a few ahead by a thread), `Player` (both, by
                             the clock of what is heard), `chime`
libs/app/      sora-app      GUI app glue: compositor connection, window buffers, event loop (`run`),
                             shared dialogs (file chooser, message box), desktop settings
user/*/                      userspace programs: init, sh, compositor, accounts (authd: the one that checks
                             passwords, started by init; useradd, userdel, passwd, groups, whoami), the apps (about, widgets, terminal,
                             files, editor, calc, monitor, settings), network tools (ping, curl, wget, nc,
                             ifconfig, host, cksum, web: a page as text, whose lib half is the agent's fetch),
                             text tools (grep, head, tail, wc, find, env, true, false, sort, uniq, cut, tr, sed,
                             diff, patch), archives (gzip, gunzip, zcat, tar, unzip), play (sound files), player (films, in a window), agent (the
                             coding/operations agent), sshd (the SSH server), tests, gfxdemo; every crate here is
                             built and installed as /bin/<name> in the system image
xtask/                       host build tool: build, image packing, run/test/e2e QEMU, screenshots with input
```

Pure libraries (`wifi`, `r8168`, `gfx`, `ui`, `proto`, `wm`, `term`, `fs`, `foreign`, `net`, `http`, `json`, `html`, `agent`, `crypto`, `ssh`,
`tls`, `flate`, `png`, `jpeg`, `wallpaper`, `sound`, `audio`, `mp4`, `h264`, `film`, `archive`, `text`, `splash`, `intro`, `users`) never make syscalls:
OS glue feeds them events and time.
That keeps them testable on the host with pixel-exact damage harnesses — keep it that way.

```
assets/                      fonts (OFL-licensed) and other data baked into the image (same paths,
                             e.g. assets/etc/apps.conf -> /etc/apps.conf, the launcher's app list;
                             its optional 4th field lists capabilities: `process` opens processes
                             by pid — the System Monitor's "End process"; `network` reconfigures
                             the network — Settings -> Network (each a resource handle reduced to
                             that one right); `services` asks init to apply service settings now —
                             Settings -> Remote Login (a write-only duplicate of init's
                             service-control channel, `sora_rt::initctl`); `secrets` uses the
                             protected secret store — the Agent entry only (a separate resource
                             with exactly `BASIC | SECRETS`, which `/bin/terminal` moves into the
                             program it starts, `sora_rt::secret::take_for_launch`))
```

Userspace is built for `aarch64-unknown-none` (hard float, NEON allowed). The kernel is built for
`aarch64-unknown-none-softfloat` so kernel entry/exit never touches FP state; FP/NEON registers are saved
only on context switch between user threads.

## Platform

- QEMU `virt`, 1+ CPUs, RAM from the device tree (never hard-code RAM size). HVF acceleration on Apple
  Silicon (`-accel hvf -cpu host`), TCG fallback (`-cpu cortex-a72`) — the kernel must work under both.
- Hardware discovery through the **device tree** passed by QEMU. No hard-coded MMIO addresses outside
  the earliest boot console.
- Devices: PL011 UART (serial console / log), GIC (v2 and/or v3, whatever HVF + TCG require), ARM generic
  timer, PSCI (power off, reset, secondary CPUs), virtio-mmio transport with virtio-gpu, virtio-input
  (keyboard + tablet), virtio-blk, virtio-rng, virtio-net, virtio-sound, PL031 RTC.
- PCI (`kernel/src/drivers/pci/`): generic ECAM host bridges from the device tree, bus scan, BARs (the
  firmware's assignment kept when complete, else assigned by the kernel), INTx through `interrupt-map`
  (shared, level), MSI and MSI-X through a GICv2m frame (HVF; TCG with `--gic 2`; not the GICv3 ITS). Every
  virtio device works on either transport (`virtio/transport.rs`: virtio-mmio or modern virtio-pci).
- PS/2 (x86_64 only, `kernel/src/arch/x86_64/input.rs`): the i8042's keyboard (scan set 1) and mouse
  (IntelliMouse wheel when offered) register as input devices next to virtio-input, on ISA lines 1 and 12.
  The mouse is relative: programs that follow the pointer handle `REL_X`/`REL_Y` as well as `ABS_X`/`ABS_Y`.
- USB (both architectures, `kernel/src/drivers/usb/`): xHCI controllers (`xhci.rs`), hubs (`hub.rs`, up to
  five deep), HID boot keyboards and mice (`desc.rs`, `hid.rs`) and mass storage (`msc.rs`: Bulk-Only with
  SCSI, block devices `usb0`, ..., LUN 0 only), found at boot by the `usb` stage, which runs before `input`
  (taking the controller ends the firmware's PS/2 emulation). Commands and control transfers are one at a
  time per controller (`Controller::admin`); HID reports and bulk completions come through the interrupt; a
  thread per controller repeats a held key. A transfer that times out abandons the device. A stick follows
  the rule for a machine's own disks below (formatted only when `data=` names it). No SuperSpeed hubs (what
  is behind one is not seen), hot-plug or UAS yet. `test` gives QEMU a stick on a root port and one with
  4 KiB blocks behind a hub, plus a keyboard behind a second hub (`qemu::pc_disk_args`).
- Realtek Ethernet (`kernel/src/drivers/r8168.rs` over `sora-r8168`, both architectures): PCIe 10ec:8168,
  revision RTL8111H/8168H only (XID 0x541; any other is logged and not written to). No PHY firmware or
  tuning, checksum offload, VLAN, jumbo frames or multicast. QEMU does not emulate it: only the library
  is tested; **never run on the real chip**.
- USB Ethernet (`usb/net.rs`): adapters of the CDC ECM class, found at boot in any of their first four
  configurations (no RNDIS, NCM or vendor protocols; no hot-plug: plug it in before power on). Their endpoints
  are `usb/stream.rs`: several transfers under way at once, into buffers that are never freed. `test` gives QEMU
  a `usb-net` on a controller of its own (10.0.4.0/24, `nics=3`) and moves the network onto it. **Never run with
  a real adapter.**
- WiFi (ADR-056; `drivers/usb/wifi.rs` over `sora-mt7601u`, adapted from OpenBSD's `mtw`): an MT7601U stick found by
  the USB scan waits for the `mt7601u` stage, after the system image is mounted, which starts it on its own thread
  with `/lib/firmware/mt7601u.bin`. That file is not in the tree: `cargo xtask firmware` fetches and verifies it into
  `firmware/` (git ignored), and images built after carry it (its license is in `assets/lib/firmware/`). The thread
  (only the first stick's) starts the radio and searches channels 1 to 13 (210 ms each, about 3 s). The network named
  in `/data/etc/wifi.conf` (`ssid = …`, `key = …`) or by `wifi.ssid=`/`wifi.key=` (`%20` for a space; the key is
  left out of the log, init's arguments and `INFO_CMDLINE`: `bootargs::Public`) is then joined (open or WPA2-PSK
  CCMP, `sora_wifi::station`) and carries the interface `wlan0`; a lost or refused link is tried again after 15 s,
  and while joined nothing is searched. A second thread, `wlan-tx`, does all sending of frames. Without a network
  named, the radio stops receiving until a search is asked for. `drivers/wlan.rs` keeps the interface's queues and
  what the last search heard: `WLAN_INFO` (155; `sora_rt::net::wlan`) reads it and may ask for another search, and a net watch
  fires when it changes. Any program may do both. Names come from the air: any bytes. The panel's network item
  (`sora-wm` `net.rs`, fed by `user/compositor/src/net.rs` from the net watch) shows the cable and these networks.
  QEMU does not emulate the chip: `cargo xtask run -- -device qemu-xhci,id=wifi -device
  usb-host,bus=wifi.0,vendorid=0x148f,productid=0x7601` passes a real stick through.
- NVMe and SATA (both architectures, `kernel/src/drivers/{nvme,ahci}.rs`): block devices `nvme0n1`, ... and
  `sda`, ... (partitions `nvme0n1p2`, `sda2`), on MSI-X, MSI or INTx (`PciDevice::hook_interrupt`). AHCI runs one
  command at a time per disk (no NCQ) and ignores optical drives. These are a machine's own disks: a sora-fs
  volume on one is mounted, but a blank one is formatted only when `data=` names it (`BlockDevice::may_format`);
  later disk drivers follow the same rule. `test` gives QEMU two of each (`disk::test_pc_disks`), each with a bad
  sector, and checks in the image files that the writes arrived; the kernel's test (`drivers/disk_tests.rs`)
  only writes to disks whose serial number starts with `sora-test`. On x86_64 the boot disk (ESP) is on q35's
  AHCI, so it shows up as the last `sdX`: never pick a disk to write to by its name alone. `test` also attaches
  disks with volumes of other systems (`disk::other_disks`, serial `other-system`), one with a bad sector, and
  fails if a byte of them changed.
- Displays (`kernel/src/drivers/display.rs`): virtio-gpu, else a firmware `simple-framebuffer` node (arm64) or
  the UEFI framebuffer in `Platform` (x86_64: a RAM shadow copied to the write-combining aperture on present), else
  QEMU `ramfb` (through `fw_cfg`), else headless; `display=virtio|simplefb|ramfb|none` forces one. The
  plain framebuffers have no hardware cursor (`DisplayInfo` flags say so; the compositor draws it) and a
  firmware one has a fixed mode.
- Two boot paths, one kernel entry (arm64 `Image` protocol: MMU off, `x0` = DTB, EL1 or EL2): QEMU
  `-kernel`/`-initrd` (default), or UEFI (`--uefi`): EDK2 runs `EFI/BOOT/BOOTAA64.EFI` from the GPT disk
  image, which loads `vibeos/kernel` + `vibeos/system.img` from the ESP and passes everything (bootargs from
  `vibeos/cmdline.txt`, initrd, GOP framebuffer, UEFI reservations) in the device tree. EDK2 must expose
  the DT (`-machine virt,acpi=off`); the kernel never parses ACPI. A GPT partition of type vibeOS data
  (`kernel/src/drivers/partition.rs`) is a data disk like any other.

## Kernel architecture

Small monolithic kernel with a handle-based object model (drivers live in the kernel; policy lives in
userspace).

- **Memory**: 4 KiB pages, 48-bit VA. Kernel in the upper half (TTBR1) with a direct map of physical RAM;
  each process owns a lower-half address space (TTBR0, ASID-tagged). W^X everywhere; kernel text read-only.
  Physical frames: a buddy allocator (`mm/buddy.rs`, `mm/frame.rs`); user pages come from it directly. Kernel
  pages (heap slabs, page tables, kernel stacks, VMO tree nodes) come from `mm/kpage.rs`: 2 MiB arenas taken at
  the lowest free address and returned when empty (one spare kept), else single fallback pages when no 2 MiB
  block is free or taking one would cross the user reserve. Kernel pages and heap objects up to 4 KiB thus
  fail only when no page is free, and stay packed in a few arenas (fallback pages and heap allocations above
  4 KiB, which come from the buddy as contiguous blocks, can still land anywhere). A 16-byte descriptor per page
  (0.4 % of RAM), carved at boot from the highest free RAM range. Kernel heap (`mm/heap.rs`): 20 size classes up
  to 2 KiB on one-page slabs behind per-CPU caches (IRQs masked, no shared lock), page-sized objects as kernel
  pages, larger ones from the buddy; empty slabs go back (8 spare per class); cheap double-free checks panic in all builds.
  `SysInfo::free_ram` is what applications can get; `info::MEMORY` (`MemInfo`) adds the free pages inside
  arenas, the free-block histogram and the heap's held vs in-use bytes.
- **Scheduling**: preemptive, per-CPU run queues ordered by fair-share virtual runtime, tickless (one-shot
  timer deadlines, no periodic balancer). Threads migrate unless pinned: placement at wake-up, idle stealing,
  push at slice expiry (invariants in `kernel/src/sched/mod.rs`; "current CPU" is stable only with IRQs
  masked or in a pinned thread). Kernel threads and user threads share one `Thread` type.
- **Objects and handles** (userspace sees `u32` handles with rights):
  `Process`, `Thread`, `Vmo` (memory object, mappable and shareable — this is how window surfaces and the
  framebuffer are shared), `Channel` (message pipe carrying bytes + handles), `File`, `Display`, `InputQueue`,
  `Socket`, `NetWatch`.
  One blocking primitive: wait on a set of handles for signals. Authority is a `Resource` handle: the root
  one (init) powers off (`POWER`), sets the machine's sound volume (`MANAGE`), opens any process by pid (`OPEN_PROCESS`, `PROCESS_OPEN`),
  reconfigures the network (`NET_ADMIN`, `NET_CONFIGURE`) and uses the secret store (`SECRETS`, never implied
  by `MANAGE`); duplicates carry a subset of those rights. init gives the session the root, the serial
  console shell the root minus `SECRETS`, `/bin/tests` everything but `POWER`.
- **Users** (ADR-058; `sora-users`): every process has a `Cred` (uid, gid, up to 16 more groups, session),
  set when it is made and never changed. A child inherits it; only `PROCESS_SPAWN_AS` with a resource carrying
  `rights::SET_USER` makes another (init has it; the session, the console shell and programs they start do
  not). `PROCESS_CRED` answers one's own. A service gets the client's uid, gid and session from the kernel with
  the connection (`sora_rt::service::Peer`). `PROCESS_OPEN` reaches only one's own processes, but for root.
  A person's desktop and all it starts run as that person; init, `authd`, sshd, the greeter and the serial
  console's shell run as root (see Accounts).
- **Permissions** are checked in the kernel on every path call: `x` on each directory of the way (a refusal
  says nothing about what is in it), `r`/`w` on open as asked (a write-only open gets no read right), `w`+`x`
  to make, remove or rename, the sticky bit, `FS_CHMOD` for the owner and root, `FS_CHOWN` for root (the owner
  may give the group to one of its own). The check and the use are under one lock. After the open, the handle
  counts. `FileSystem` methods take the `&Cred`, so a path that forgets it does not compile; `Node::lookup`
  and `fs::lookup` ask nothing and are for the kernel's own use. A new file is made with its owner and mode in
  one step (`fs::MODE` of the open flags). sora-fs keeps uid and gid in the inode and checks nothing; its
  superblock bit `RO_OWNERS` makes an older SORAOS mount the volume read only. The system image is root's,
  read-only for everybody (555 on folders and programs, 444 on the rest); `/disks` is root's and the
  administrators' (750/640, `Gid::ADMIN`). Starting a program takes `x` (root too needs one `x` bit). A
  listing carries each name's owner, group and mode (`DirEntry`). The shell has `chmod`, `chown`, `chgrp`,
  `id` and `ls -l` (names only for `root` and group `admin` until there are accounts); `test -r -w -x`
  answer by the mode. A program that saves by writing a new file and renaming it keeps the old one's mode,
  owner and group (`sora_rt::fs::create_replacement`, `keep`); a new copy takes the source's mode.
- **Syscalls**: `svc #0`, number in `x8`, arguments in `x0..x5`, result in `x0` (negative = `-errno`).
  Numbers and structs live in `libs/abi` and nowhere else.
- **Filesystem**: read-only system image at `/` (loaded by QEMU `-initrd`, files mapped zero-copy) and the
  persistent `sora-fs` volume on virtio-blk at `/data` (`kernel/src/fs/disk.rs`; copy-on-write, committed in
  the background, on sync and at power off). A small VFS with a mount table in the kernel. Userspace uses
  the std-like API in `libs/rt/src/fs.rs`.
- **Disks of other systems** (`kernel/src/fs/foreign.rs` over `sora-foreign`, ADR-051): every FAT, ext2/3/4 or
  NTFS volume found is mounted **read only** at `/disks/<device>-<label>`; `/disks/volumes.txt` lists them and says
  why the others cannot be read. The disks are looked at when `/disks` is first opened, not at boot. Nothing here
  can write to a disk, and these partitions are never block devices: keep it so. They are the only place with
  symbolic links (`KIND_LINK` in listings; opening or `metadata` follows them, never out of the volume): a program
  that goes down a tree skips those to directories (`DirEntry::is_dir_link`). A folder's size there is
  `fs::UNCOUNTED`. A damaged folder lists what can be read and then an error: a program that goes through one says
  so (never `flatten()` a `read_dir`). A file that may not be right (its size does not fit its blocks, the two
  tables of a FAT say different things of it, its NTFS record does not have the name it was found by) gives all its
  bytes and then an error: a program that copies keeps them, says so, and does not let them replace anything (`cp`,
  `mv` and Files copy beside what is there, and rename over it when the copy is whole). `FILE_GET_VMO` of one fails:
  a map has no way to say it. Every byte read may be hostile: the reasons
  for each check are in `libs/foreign/src/lib.rs`, and each refusal has a test that changes a volume
  (`tests/changed.rs`). A new check also has to pass on volumes that others used for a while, and on some that
  Windows itself made (`tests/compare.rs`; public images are named in ADR-051): the fixtures are too tidy to show a
  false alarm.
- **Secret store** (`kernel/src/fs/secrets.rs`, `sora_rt::secret`): records in `/data/.secrets`
  (`sora_abi::fs::SECRETS_DIR` at the root of the data volume). No path-taking call reaches it: every path from
  userspace becomes a `fs::UserPath` (normalised lexically: `.`, `..`, repeated slashes; then the mount that serves
  it), which refuses the store and anything below it with `ACCESS`, whether or not it exists (open, create, mkdir,
  unlink, rmdir, rename from or to, stat, statfs, spawn); listings of the volume's root leave it out. Record names
  and contents are protected; that a store exists, and that it changed, is visible (`stat("/data").size` counts its
  entry, the root's mtime and `statfs` move). Only
  `SECRET_READ`/`SECRET_WRITE`/`SECRET_REMOVE` (83..=85) reach it, with a resource carrying `rights::SECRETS`,
  and each only the calling process's user's records (root's in the store itself, another user's in `.u<uid>`
  below it);
  names `[a-z0-9_-]{1,32}`, records up to 4 KiB of opaque bytes, written to a temporary file, renamed and
  committed before the call returns (a temporary file a crash left behind is removed with the record).
  `SecretKeeper::from_startup` keeps the handle reduced to exactly
  `SECRETS` (it can be neither moved nor duplicated). Not protected: the disk image on the host (no encryption
  at rest), old blocks of a replaced or removed record (copy-on-write, no secure delete), and a kernel without
  this guard booted on the same disk.
- **Network** (`kernel/src/net/`, `drivers/net.rs`, `drivers/virtio/net.rs`): one interface plus loopback, IPv4 only
  (TLS is userspace: see TLS below). Cards (virtio-net, RTL8111H, USB CDC ECM) are `eth0`, `eth1`... in the order found; the
  interface is on the first with a link, a card found later included, and moves when that changes: a DHCP lease (and
  its connections) does not move with it, a static configuration does. Without any link it stays where it is. What
  the other cards receive is dropped. No way to pin a card yet.
  The `sora-net` stack runs behind one mutex; a `net` kernel thread does the device- and
  time-driven work (woken by the NIC interrupt and the stack's one-shot deadline: an idle network takes no wakeups).
  Sockets are `Socket` objects (`READABLE`/`WRITABLE`/`PEER_CLOSED`), syscalls 140..=159 (`sora_abi::net` documents
  the model). DHCP in the background by default; kernel command line `ip=ADDR/PREFIX,GATEWAY[,DNS]` or `net=off`. Name
  resolution is userspace (`sora_rt::net::Resolver`, `/etc/hosts`). Userspace uses `libs/rt/src/net.rs`. Whoever shows
  the interface waits on a net watch (`NET_WATCH`, signalled on link and configuration changes, never for traffic)
  instead of polling. The saved configuration is `/data/etc/net.conf` (format and checks in `sora_http::netconf`;
  written by Settings, applied by init): defaults (DHCP) < the file < the command line. Memory: no network
  allocation needs a block above one page except a datagram's own bytes (fallible: refused or dropped, counted).
  TCP buffers (`sora_net::ring`) have a fixed capacity charged to the buffer budget at setup but hold 4 KiB pages
  only while data sits in them (an idle connection: none); a page that cannot be had refuses a send
  (`NO_MEMORY`) or drops a segment (resent). Syscalls move stream data a page at a time; the socket table,
  readiness batches and `NET_SOCKETS` work in page-sized pieces; loopback segments shrink to a page when no
  larger block is free.
- **Randomness** (`kernel/src/random.rs`): one kernel CSPRNG (`sora_crypto::rand::Csprng`, ChaCha20 with
  fast key erasure) seeded from the entropy source (`drivers/entropy.rs`: virtio-rng, else x86_64 RDRAND, ADR-057; `norng` leaves RDRAND out) on first use and reseeded at most once a
  minute; each request expands a one-use key outside the lock. `RANDOM` (160) fills a user buffer
  (`sora_rt::random::fill`). It **fails closed**: no entropy source, `UNSUPPORTED`, never weak bytes. Kernel
  code takes randomness from `random::fill`, not from the entropy driver. The network stack gets two separate
  draws: its ISN/port SipHash key and the seed of the generator for values sent in the clear (`sora_net::rng`).
- **Sound** (ADR-053; `kernel/src/drivers/audio.rs`, drivers `virtio/snd.rs` and `hda.rs`, syscalls 161..=166, documented
  in `sora_abi::audio`): output only, one device, one form everywhere in the kernel (48 kHz, two channels, 16 bits). A
  program's `AudioStream` is a queue of a third of a second; the device's interrupt adds the streams up, 10 ms at a time
  (`sora_sound::mix`): no thread and no daemon takes part, and what runs there must stay short and must not allocate. The
  device runs only while there is something to hear (a kernel thread stops it after half a second of silence).
  `WRITABLE` is the only thing a player waits for; `Info::heard` is the clock that pictures follow. Programs use
  `sora_rt::audio` (`Stream`) or, for files, `sora_media`; what is read or converted happens there, never in the kernel.
  The machine's volume is the compositor's (`AUDIO_MASTER` needs `MANAGE`; `volume` and `muted` in `desktop.conf`).
  HD Audio codecs are read by a thread after boot, so the first `AUDIO_OPEN` may wait for it. A machine without a device
  answers `NOT_FOUND`: programs say so and go on. No recording, HDMI, USB or Bluetooth sound.
- **Data-independent timing**: on CPUs with FEAT_DIT (Apple Silicon under HVF; not TCG's cortex-a72) every CPU
  sets PSTATE.DIT at bring-up and every user thread starts with it in its SPSR (`arch::cpu::enable_dit`,
  `TrapFrame::new_user`); the `nodit` boot argument turns it off for measurements.
- **TLS** (`libs/tls`, glue `sora_rt::tls`): a TLS 1.3 client only (RFC 8446). Suites `TLS_CHACHA20_POLY1305_SHA256`
  (preferred), `TLS_AES_128_GCM_SHA256`, `TLS_AES_256_GCM_SHA384`; x25519 only (a HelloRetryRequest for another group
  is a clear error: no constant-time P-256 yet); server certificates ECDSA P-256/P-384, RSA 2048..8192 (PSS in
  CertificateVerify, PKCS#1 v1.5 in certificates), Ed25519; SHA-1/MD5 refused. X.509 validation: strict DER
  (tolerated: an explicit `critical FALSE`/`cA FALSE`, RSA signature algorithms with absent parameters; subjectAltName
  entries must have their exact GeneralName form), path building with backtracking and budgets,
  basicConstraints/pathLen, keyUsage, EKU (serverAuth on the leaf; serverAuth or anyExtendedKeyUsage on intermediates;
  a system root's EKU not enforced), name constraints (DNS/IP checked; rfc822/URI/otherName... satisfied unless a SAN
  of that form is below, else fail closed; directoryName fails closed), host names from subjectAltName only (RFC 6125
  wildcards, no `_`, no CN fallback, no Public Suffix List), names compared as DER bytes. An EOF without close_notify
  is an error, never a clean end. Absent: TLS 1.2 and older, resumption/PSK, 0-RTT, client certificates (a
  CertificateRequest gets an empty Certificate), revocation (no CRL/OCSP) and distrust-after dates, an "insecure"
  switch. Trust store: `/etc/ssl/roots.bin`, built by xtask at image-build time from the build host's CA bundle
  (`--ca-bundle FILE`; no bundle = no roots, HTTPS fails closed; never committed or downloaded), indexed by subject,
  mapped zero-copy; the image inherits whatever the build host's bundle trusts (locally added corporate or development
  roots too: the list is in `target/vibeos/<profile>/roots*.txt`). Plus the user's `/data/etc/ssl/certs/*.pem`, each
  certificate classified on its own (a file holding a device's leaf and its private CA trusts that CA for every name):
  one with basicConstraints cA=TRUE, keyCertSign if keyUsage is present and serverAuth or anyExtendedKeyUsage if
  extKeyUsage is present is a CA for every name; any other is pinned (accepted only as the exact server certificate,
  the leaf checks still applied). Each is logged to the console (escaped, capped, with a summary of the counts).
  Anything that can write `/data/etc/ssl/certs` controls HTTPS trust. No entropy or no wall clock: fails closed.
  `curl`/`wget` speak `https://` (curl exit 60 certificate refused, 35 handshake/no TLS 1.3/no entropy, 56 truncated;
  wget 5 verification, 4 network; `wget -T` also bounds reads, 900 s by default; curl `--max-time`,
  `--connect-timeout`). Redirects follow curl/wget: https -> http is followed (credential headers — `Authorization`,
  `Proxy-Authorization`, `Cookie`, `X-Api-Key` — dropped whenever the scheme, host or port changes), 307/308 resend
  the body. Programs that only use `net::HttpConnector` do not link TLS (`tls::HttpsConnector` does both schemes).

## Accounts

`/data/etc/users` and `groups` (text, no passwords; `sora_users::accounts`) and `shadow` (Argon2id,
root only). root is 0, people start at 1000, a number is never reused; group `admin`; the first account is
an administrator. `useradd`, `userdel`, `passwd`, `groups`, `whoami`; only root writes the files. `/bin/authd`
(started by init when there is a `/data`, and again after 1, 2, 4, 8, then every 16 s whenever it ends) alone checks
passwords (`sora_users::auth`: caller named by the kernel, wait doubling 1..30 s per caller and name, an unknown name
costs and answers the same). The kernel lets only root register the service name `auth` (`kernel/src/object/service.rs`),
so nobody answers in its place while it is not running. Each account
has `/data/home/NAME` (700); the first one takes what was in `/data/home` (`authd::homes`, finished after a
power cut at boot; scripts and programs in `/data` gain `x`).

**Who enters** (`user/init/src/main.rs`, `entry`): without `/data`, or with `nologin` on the command line (`screenshot`
and `e2e` add it, but for the phases that say `login`), the desktop is root's, with no password. Else the account
in `/data/etc/autologin` enters without being asked. Else the compositor runs first as the **greeter** (as root, with
`MANAGE | POWER` only, taking no programs): the first-account screen while no account has a password, the login after.
It tells init who got in through a channel only it has, and ends; init starts the desktop as that person (`HOME`,
`USER`, cwd). Files that cannot be read lead to the login and are not written over.

**Lock and sign out** (quick menu; Logo+L locks), for accounts with a password only: without one nobody could get back
in, so the menu has neither. The screens are `sora-wm`'s (`gate.rs`: pure, it asks the host and is told the answer);
while one is up nothing of the session is painted and no key, click or motion reaches it, keys held across the unlock
included. `user/compositor/src/gate.rs` asks `authd` without blocking the frame loop and gives up after 60 s; only
"right" opens, anything else (no `authd`, no answer) does not. Restart and Shut down work meanwhile on the login; the
lock has neither button. When a person's desktop ends, signed out or crashed, init kills every process of theirs and
the login comes back; an account without a password (`autologin`) gets its desktop back instead, as at boot.

A person's session's resource is `MANAGE | OPEN_PROCESS | SECRETS | POWER`: no `NET_ADMIN` and no service control, so Settings -> Network and Remote Login only show
(until there is a way to ask for a password). The compositor accepts clients of its own user only. A
person's settings are in `$HOME/.config/` (`sora_rt::env::settings_file`; `/data/etc` is read while they
have none), agent sessions in `$HOME/.agent`, thumbnails in `$HOME/.cache`.

Not done yet: `sudo`; `userdel` leaves the user's secret store on the disk; secrets stored before the first account
stay root's.

## Graphics and UI

- Pixel format everywhere: `u32` `0xAARRGGBB`, **premultiplied alpha** (matches virtio-gpu `B8G8R8A8`).
- The kernel exposes the display as a `Display` object (mode info, framebuffer `Vmo`, `present(rects)`).
- **Boot animation** (two parts, ADR-050 and ADR-055). The kernel's (`kernel/src/splash.rs` over `sora-splash`:
  a satellite among stars) is a thread started right after the `display` stage (which comes before the disk and
  USB stages for it); boot never waits for it. The first framebuffer mapping, present or mode change by userspace
  ends it, so **map the screen last**, when you are about to draw. The compositor maps after building its engine and
  goes on from there (`user/compositor/src/intro.rs` over `sora-intro`), 2 s by the clock, however few frames that
  is. The two meet without a seam because both paint the ground with `Splash::paint` and take the satellite's place
  from the uptime alone (`sora_splash::angle`): change them together. A key or a click skips it, "reduce motion"
  leaves out the compositor's part, `nosplash` both; init adds `nosplash` when it restarts the desktop. `test`,
  `utest`, `gfxdemo` and `archtest` boots have none. A test that waits for the desktop waits for
  `compositor: ready`, never for a time.
- The **compositor is a userspace process**. Clients render into shared `Vmo` surfaces and talk to the
  compositor over a `Channel`. Damage-tracked: only changed rectangles are composited and flushed.
- **Wallpapers** (ADR-052): `sora-wm` asks for one (`HostAction::LoadWallpaper`) and the compositor's thread makes it
  (`user/compositor/src/wallload.rs`): nothing that reads or scales a picture runs in the frame loop. Pictures live in
  `/data/wallpapers`; one that cannot be read gives way to the default and stays the one chosen. The first frame waits
  up to 250 ms for it; on a slow machine the desktop starts on a plain colour, so a test that looks at the screen waits
  for the log line `compositor: wallpaper ...` first (`xtask`'s `Session` does).
- **Video** (ADR-054): decoded by the processor (`sora-h264`) and painted into the window's own pixels at its size
  (`sora_gfx::YuvPainter`, whole numbers only). `sora_media::Video` is `SIGNALED` when the next picture is due: a player
  waits for that and for its sound's `WRITABLE`, never for time to pass, and paints from `Context::request_frame`. A
  decoder gives exactly the pictures of the standard: any difference to ffmpeg is a defect. Nothing in a file may make
  it panic, or take memory by a number that the file says.
- `sora-gfx` is pure computation (no syscalls, no globals) so it is unit-tested and benchmarked on the host.
- **UI scale** (100/125/150/175/200 %, a desktop setting like the resolution): sizes given to the toolkit
  (builder widths, paddings, icon sizes, `WindowOptions`) are *logical* units; `sora_ui::Scale::px` turns
  them into physical pixels (the rounding and hairline rule lives there), so layout, damage and drawing stay in
  integer pixels and text/icons are rasterized at the scaled size. The wire protocol and the compositor are
  physical; custom canvases scale their own lengths with `CanvasDraw::px`. At 100 % output is unchanged.

## Command line

- **Streams**: a command-line program gets startup handles 0 = input and 1 = output (byte streams: a
  channel, the console or a file) and, in a terminal, a `sora_rt::tty` control channel (window size,
  Ctrl-C). The **error stream** is optional and declared, never guessed: `Command::stderr(h)` appends `h`
  last and records its index in the startup blob after the environment (`"\x1d"`, `stderr=N`; never
  inherited), where `process::take_stderr` finds it (the control channel and init's lookups skip it).
  Without one, messages go with the output, in order (one buffer: what every program started the old way
  sees, `session::capture`, the terminals and sshd with a pty included); `cli::Out::err()` writes one
  message either way (with a stream: whole, when the writer drops; a closed one drops it). Every tool sends
  usage errors, "cannot open" and warnings there; what was asked for (`--help`, diff's report) stays on
  the output. A shell gives a program one only when its errors go elsewhere than its output. Ctrl-C
  rule: a parent delivers INTERRUPT to a child that declared CATCH_INTERRUPT and terminates any other
  child. Type-ahead (a tty's
  INTR; the GUI terminal, the serial console and sshd alike): a typed Ctrl-C is never held back; the
  terminal side drops the input it still holds (`Session::discard_pending_input`), bytes the program's
  queue already took stay ahead of it. The shell drops those: at the prompt the Ctrl-C discards the line
  and the queued input; a Ctrl-C that ends the foreground job discards the input queued behind it (one
  a program caught leaves the queue to it). Nothing typed before a Ctrl-C runs after it (input and
  notices are two queues: a paste holding a Ctrl-C may lose what follows it too).
- **Sessions** (`sora_rt::session`): the terminal side of that convention, shared by the GUI terminal, the
  serial console and any remote shell: `Session::spawn(cmd, Some(winsize))`, `read_output(budget, f)`
  (back-pressure, bounded work per call), `send`/`flush`/`close_input`, `set_size`, `interrupt` (applies the
  rule), `try_status`, `kill`; never blocks, its handles go into any wait set. `Child` is the same rule for a
  program whose streams the caller wired. `capture(cmd, input, max_output, deadline)` runs a program to
  completion: output bounded (`truncated`), killed at the deadline (`timed_out`), exit code.
- **Environment** (`sora_rt::env`): the working directory and variables travel in the startup argument blob
  after the arguments (behind the marker element `"\x1e"`; all of it within `process::ARGS_ROOM`, 4081
  bytes: `limits::ARGS_MAX` less the room an error stream's declaration needs, kept always; else
  `TOO_BIG`), are parsed on first use and inherited by children
  (`Command::current_dir`/`env`/`env_remove`/`env_clear`). Relative paths in `sora_rt::fs` resolve against
  the working directory (default `/data`, else `/`); the kernel and `Command::new` take absolute paths only.
- **Shell** (`/bin/sh`; its pure half — parser into a tree, expansion, arithmetic, `test`/`[[`, `printf`,
  `read` splitting, patterns — is the host-tested library in `user/sh/src/`, the binary runs the tree):
  interactive, `sh -c '<commands>' [name [args]]` or `sh <script> [args]`; text is parsed once, then run;
  exit status of the last command. A command is a function, a builtin, a path, or a name in `/bin` (no search
  path; `run NAME` skips functions and builtins, `command NAME` functions). A file the kernel refuses as not a
  program runs as a script (`user/sh/src/script.rs`): `#!/abs/interpreter [one-arg]` → `interpreter [arg]
  <path> <args>` (`<path>` as named; an interpreter that is not a program is an error, 126); text without
  `#!` → `/bin/sh <path> <args>`; binary → 126. Running a file by its path takes `x` (`chmod +x hello.sh`, then
  `./hello.sh`; without it: permission denied, 126); `sh hello.sh` only reads it. Positional parameters are the shell's own (never inherited: `./b.sh "$@"`), a
  function's or a `. FILE args` its own: `$0` (the script as named; `sh -c`: the name after the commands,
  else `sh`), `$1`..`$9` (`$10` is `$1` then `0`), `${10}`.., `$#`, `$@`, `$*`, `shift [n]` (past `$#`:
  error, status 1).
  **Language**: `;`, `&`, newlines, `#` comments, `&&`, `||`, `!`, `a | b` (at most 16 stages), `{ ...; }`,
  `if/elif/else/fi`, `while`/`until ...; do ...; done`, `for NAME [in WORDS]; do`, `for ((i=0; i<n; i++))`,
  `case WORD in PAT|PAT) ...;; esac` (`*`, `?`, `[a-z]`/`[!x]` classes; `;&`/`;;&` refused), `((expr))`
  (status 0 if not zero), `time PIPELINE` (then `real 0mS.MMMs` on its own line, as bash; no user/sys),
  `[[ expr ]]` (`test`'s operators plus `&&` `||` `!` `( )`, `==`/`!=` with a pattern on the right,
  `-eq`... comparing arithmetic expressions (empty is 0, a name is a variable; `[`/`test` stay strict); words
  are expanded only when needed (`&&`/`||` skip the rest); no splitting, no `=~`), `name() { ...; }` /
  `function name { ...; }` (`local`, `local -r` accepted, `return [n]`), `break [n]`, `continue [n]` (they
  do not reach a loop outside the function), `. FILE`/`source FILE [args]`; `NAME+=value` appends (also in
  `local`/`export`). Redirections `> >> < <<WORD <<'WORD' <<-WORD <<<WORD` on any command, compound commands
  and functions included (as a whole); `<(...)`/`>(...)` are refused with what to use instead; `/dev/null`
  is provided by the shell in redirections only (empty input; output dropped — for a background program its
  writes fail).
  **Errors** have a stream of their own, as in bash: `2>FILE`, `2>>FILE`, `2>&1`, `>&2`/`1>&2`, `&>FILE`,
  `&>>FILE`, `a |& b` (`2>&1 |`), applied in order (`>f 2>&1` both to f; `2>&1 >f` errors where the output
  was); `1>`/`0<` are `>`/`<`, `1>&1`/`2>&2` nothing; any other stream number or `N>&M` is a syntax error
  naming it. Unless redirected apart, the error stream is the output (a shell started without one, as
  terminals start it, writes both in one buffer, in order); apart, the shell keeps the order of its own
  writes to the two (not across programs, nor over SSH); a pipeline stage's errors go to the shell's error
  destination, not into the pipe (in a terminal: straight to it, before the pipe's output); `$(...)`
  captures the output only (`$(cmd 2>&1)` both). A redirection that cannot be made reports where those
  before it sent errors (`2>/dev/null >/bad` says nothing, `>/bad 2>/dev/null` does). The shell's own
  messages (syntax errors, not found — where the command's errors go, so `2>/dev/null` hides it —, builtin
  errors, `${N:?}`, `set -x`, `time`, job notices, `read -p`'s prompt) are on it; the `> ` prompt is not.
  **Expansion**: first, when parsed, brace expansion (`a{b,c}d`, nested; `{1..10}`, `{05..1..2}`, `{a..e}`;
  not in quotes, `{x}`/`{}` literal; any `i64` ends; at most 65536 words per word and 8 MiB of words per
  script, counted before anything is made) and `~`/`~/x` (`$HOME`; at a word's start, in `${N:-~}` and its
  kind unquoted, and after `=`/`:` in an assignment or an argument that looks like one, `export P=~/b:~/c`,
  as bash outside POSIX mode). `$NAME`, `${NAME}`, `$?` (also right after a `$(...)` in the same
  command), `$$`, `$!`, `$RANDOM`, `$LINENO`; unless set or inherited, `$HOME` (`/data`, else `/`), `$PWD`
  (the working directory), `$SHELL` (`/bin/sh`), `$USER` (`vibe`), `$TMPDIR` (`/data/tmp`, made when first
  read) read as defaults (not exported: `export HOME` exports it; `HOME+=x` appends to the default; `unset`
  removes it until assigned, `unset HOME; cd` is `HOME not set`); `cd` sets `OLDPWD` (and `PWD` once set),
  `cd -` goes back. No `FUNCNAME`. `${N:-w}`, `${N:=w}`, `${N:+w}`, `${N:?msg}` and the same without the colon (unset only),
  `${#N}`, `${N#p}` `##` `%` `%%`, `${N/p/r}` `//` `/#` `/%` (one pass, linear: `O(value × pattern)`),
  `${N^^}` `${N,,}` `^` `,`, `${N:off[:len]}`; on `@`/`*` too (`${@:2}`, `${@:2:1}`, `${@:-w}`; unquoted, an
  empty argument vanishes as in `$@`); `$'...'`
  inside `"${N/p/r}"` is ANSI-C quoting (bash's extquote). `$(...)` and backquotes (nested; run inside the
  shell like a subshell — variables, `cd`, functions and options changed there stay there, `set -e`
  included: it applies inside; output at most 1 MiB, NULs and trailing newlines removed; `$(< FILE)` reads
  the file); `$((...))` (64-bit, wraps on overflow; division by zero is an error; `16#ff`, `2#1010`,
  `10#$n`, bases 2..64, `0x` alone is 0; a variable whose value is not a number is evaluated as an
  expression, at most 32 levels deep; long operator chains are flat, never deep; side effects run left to
  right as written, so `i += i++` is not bash's value); `'...'`, `"..."`, `\`, `$'\n\t\xHH'`;
  `*`/`?`/`[...]` filename patterns. **The splitting rule** (deliberately not POSIX): a variable or
  parameter is never split nor a pattern (`$x` is one word; unquoted and empty, it vanishes); an unquoted
  `$(...)` is split at spaces, tabs and newlines, `"$(...)"` is one word; `$@`/`"$@"` give one word per
  argument (`$@`: an empty one vanishes); substituted text is never a pattern (in `case`, `[[ == ]]` and
  `${x#p}` too). `IFS` is used by `read` only.
  **Builtins** (run in the shell): `echo [-n] [-e]` (`-e`: `printf %b`'s escapes, `\c` ends the output),
  `printf [-v NAME]` (also `%f %e %g` with C's rounding, `%q`, `%ld`-style length modifiers ignored; reading
  a float is exact up to 15 significant digits and powers of ten up to 22, else within an ulp or two —
  `core`'s exact parser would add 17 KiB; widths and precisions above 4096 count as 4096),
  `read [-r] [-p PROMPT] [NAME...]`
  (last name takes the rest; status 1 at the end of input), `test`/`[`, `true`, `false`, `:`, `set [-eux]
  [-o errexit|nounset|pipefail|xtrace] [-- args]`, `export`, `unset [-f|-v]` (a name that is no variable but
  a function removes the function), `local`, `shift`, `exit`, `return` (statuses modulo 256; not a number: 255 and a message), `break`,
  `continue`, `.`/`source` (`. /dev/null` is empty), `wait [pid]`, `command -v`, `type`, `which`, `sleep N[smh]`, `seq`, `basename`,
  `dirname`, `mktemp [-d]` (in `$TMPDIR`), `tee [-a]`, `date [-u] [+FORMAT]`, the file
  commands (`ls cat cd pwd mkdir rm rmdir mv cp touch write df stat sync`), `jobs kill ps threads mem uptime
  uname history clear help poweroff reboot`. `declare`, `typeset`, `readonly`, `trap`, `eval`, `alias`,
  `shopt`, `let`, `exec`, `getopts`, `mapfile`, `pushd`/`popd`... are refused with what to use instead
  (status 2), as are arrays, `${!N}`, `=~`, subshells `( ... )` (use `{ ...; }` or `sh -c`), process
  substitution.
  **Options**: `set -e`: a failing simple command, `((...))`, `[[ ]]` or pipeline ends the shell with its
  status, except in an `if`/`while`/`until` condition, left of `&&`/`||` and after `!` — a function called
  there included, its whole body (a compound command fails through the command inside it; an assignment
  fails with its `$(...)`). `set -u`: an unset variable is an error (not in `${N:-w}` and its kind; in
  arithmetic too). `set -x`: `+ command` before each simple command. `set -o pipefail`: a pipeline's status
  is its last (rightmost) failing stage's, the in-shell stage included.
  **Running**: builtins, compound commands and functions run in the shell; in a pipeline at most one stage
  does (the compound command or function, else a last builtin — so `cmd | while read l; do ...; done` and
  `cmd | read x` keep their variables), the others are processes (builtins as `sh --builtin`); a second such
  stage, or `&` on one, is an error; `exit` in the in-shell stage ends that stage only (its status). Ctrl-C
  stops everything at once, loops of builtins included: the shell looks at its terminal control channel
  every 32 commands or loop turns (no system call per command) and in every wait (`read`, `sleep`, a full
  output, programs); after it, output to a pipe that is being abandoned is dropped, never waited
  for (the shell's own output gets 2 s), the status is 130 and `^C` goes to the terminal once its output is
  the shell's own again. Errors: syntax errors name what was expected; they are found when the text is
  parsed, so nothing of a script runs, even when the error (a brace limit too) is in a branch never taken;
  in a script, multi-line `-c` text or a `. FILE`, messages start `NAME: line N:`; expansion errors
  (`${N:?}`, `$((1/0))`, `set -u`, a value too large) end a script with status 1 (as bash 3.2 does for
  `$((...))`; inside `$(...)` only the substitution, its text kept); an arithmetic error in `((...))`,
  `for ((...))` or `[[ ]]`'s `-eq`... only fails that command (status 1, a message), so
  `if [[ $ans -eq 1 ]]` with bad input takes the `else` branch.
  Limits, each a clear error (never an allocation failure): 64 levels of syntactic nesting, 200 of function
  calls + substitutions + `.` files (and a stack guard), 1 MiB of script (126), of `-c` text, of
  substitution output, of here-document and of a line `read` takes (continuations included; the rest is the
  next line), 16 MiB of expanded words per command, 16 MiB of `printf` output, 4 MiB per variable and 64 MiB
  for all of them (an assignment past it fails with a message, status 1). `${N//PATTERN/}` costs value
  length × pattern length and a long literal pattern is not interruptible by Ctrl-C.
  Interactive: an unfinished construct continues on a `> ` prompt (Ctrl-C drops it) and the history keeps it
  as one line. Status: 127 not found, 126 cannot execute, 130 Ctrl-C, 128+n killed/crashed, 2 syntax or
  usage. On the serial console the shell runs a second shell in a session, so Ctrl-C (byte 0x03) follows the
  same rule as in the GUI terminal; `TERM=dumb` keeps the output plain text.
- **Tools**: `grep TEXT` (fixed strings by default; `-E` extended / `-G` basic regex, `-F`, `-e PAT` (repeatable),
  `-i -n -v -r -l -c -q -o -w -x`), `head`/`tail` (`-n N`), `wc` (`-l -w -c`), `find` (`-name PATTERN`, `-type
  f|d`), `env`, `true`, `false`, `sort` (`-r -n -f -b -u -s -t SEP` `-k N[.C][bfnr][,M[.C][bfnr]]`, stable, input
  up to 64 MiB), `uniq` (`-c -d -u -i`), `cut` (`-b/-c/-f LIST -d DELIM -s --complement`), `tr` (`-c -d -s`,
  ranges, `[:class:]`, `\n \t \NNN`; input stream only), `sed` (`-n -E/-r -i[SUFFIX] -e -f`; basic regex without
  `-E`; commands `s y p d q Q a i c = n {}` `#`, addresses N, `$`, `/re/[I]`, ranges, `0,/re/`, `addr,+N`, `!`; `s`
  flags `g p i/I N`; no hold space, branches, `N/P/D`, `r/w`), `diff` (unified, `-U N -q -r`, files up to 32 MiB,
  exit 0 same / 1 different / 2 trouble), `patch` (`-p N -R --dry-run -i FILE [FILE]`; unified diffs, several
  files, exact context then offset search, no fuzz; refuses absolute and `..` names after `-p`, no `-p`: the base
  name; each file written whole and atomically or not at all, no `.rej`; exit 1 a file failed, 2 trouble); files as
  arguments, or the input stream. Regex syntax (`sora_text::regex`): leftmost-longest, linear time, no
  back-references, counted repeats up to 1000.
- **Archives**: `gzip [-d -c -k -f -t -n -v -q -1..-9] [FILE...]` (`FILE` <-> `FILE.gz`, input removed unless
  `-k`/`-c`, an existing output kept unless `-f`; no file: the streams), `gunzip` (= `gzip -d`), `zcat`
  (= `gzip -dc`); multi-member files decode as one, zero padding after the last member is skipped, other
  trailing bytes are a warning after all the data (status 2). `tar -c|-x|-t [-z] [-v] [-f FILE] [-C DIR]
  [--strip-components N] [NAME...]` (bundled `-czf F` or old-style `czf F`; gzip detected when reading;
  ustar + pax written, ustar/pax/GNU read; NAME: exact, directory or `*`/`?` pattern). `unzip [-l] [-o] [-q]
  [-d DIR] FILE.zip [MEMBER...]` (stored and deflated, zip64; existing files kept unless `-o`). Extraction
  rules (`user/tar/src/cli.rs`, `user/unzip/src/cli.rs`): every file is streamed (64 KiB buffers, whatever
  the expansion) to a temporary name beside its target and renamed into place when complete and checked (a
  corrupt or truncated archive, a full disk, Ctrl-C: no partial file); names that are absolute, contain `..`,
  are empty, not UTF-8 or longer than 4096 bytes are refused; links, devices, FIFOs and unknown types are
  skipped (never followed or emulated); each refusal is a message and status 1, the rest is extracted;
  `tar` stores each file's and folder's mode and gives it back (not the owner; a folder that was there keeps
  its own); `unzip` ignores permissions; file times kept (directory times not: a directory cannot be opened
  for writing). Bounds: pax/GNU extended headers 256 KiB, gzip name/comment 64 KiB (1 KiB kept), zip
  central directory 16 MiB (read whole; entry count checked against it), zip entries inflated to at most
  their declared size + 1 byte; overlapping zip entries refuse the archive. No compression output to a
  terminal check (a pipe and a terminal are both channels).
- **Remote shell** (`/bin/sshd` on the pure `sora-ssh`, whose docs hold the threat model): off by default;
  enabled by `/data/etc/sshd.conf` (`enabled = yes`, `port = 22`) or the boot argument `sshd=on|off|PORT`
  (defaults < file < command line; init starts it). One suite only: `curve25519-sha256`, `ssh-ed25519`,
  `chacha20-poly1305@openssh.com`, strict KEX required (OpenSSH >= 9.6). Public-key login only, `ssh-ed25519`
  keys from `/data/etc/ssh/authorized_keys` (re-read per connection; lines with options are refused); any
  user name. Host key `/data/etc/ssh/host_ed25519_key` (+ `.pub`), made on first start; no entropy
  source, no sshd. `ssh host` gets `/bin/sh` in a pty (Ctrl-C byte -> the Ctrl-C rule, window changes),
  `ssh host CMD` runs `sh -c CMD` on plain streams (`TERM=dumb`; its error stream is the client's stderr,
  SSH extended data; a pty has one stream) with its exit status; `env` passes `LANG`, `LC_*` and (without a
  pty) `TERM`. In a pty, Ctrl-C follows the type-ahead rule above
  (`sora_ssh::typed`). Refused: forwarding of any kind, agent/X11, subsystems (no sftp/scp). The shell
  gets no root resource (no `poweroff`); ending a session kills `sh`, not what it started. Limits: 6
  connections, 3 authenticating (when full, a newcomer pushes out a random connection of the lowest class
  present: no identification yet, else key exchange not finished; refused if all have keys in place:
  `sora_ssh::admit`; identification 5 s, key exchange 10 s, login
  30 s from the connection's start), 2 sessions each, 4 accepts per loop turn, `authorized_keys` read at
  the first key offered, lines about unauthenticated connections rate-limited; an idle client is probed every
  `alive_interval` s (sshd.conf, 60) and dropped after `alive_count` (3) unanswered probes. init restarts
  a crashed or killed sshd (backoff 1..16 s, 5 times; to stop it, set `enabled = no` first), not one that
  refused to start (exit 2 settings, 3 no entropy/host key/port).
  **Settings -> Remote Login** manages it with the mouse, effective at once: on/off, port, "how to connect"
  (`ssh -p PORT sora@ADDR`, following the net watch), the host key's fingerprint (never the private key file),
  `authorized_keys` (list with fingerprints, refused lines shown, add by paste or `.pub` file, remove with a
  confirmation; private keys, also a bare OpenSSH key body, refused and never stored or logged; erased: the key
  field's buffer and undo history and the file read buffer; not reached: the compositor's clipboard, text shaped
  for display).
  `authorized_keys` is bytes for both sshd and the page: each line judged alone; a line that is not valid UTF-8
  anywhere, comment included, is refused by sshd (logged; OpenSSH would accept a Latin-1 comment) and listed as
  refused (removable) by the page. Edits re-read the file first; a removal names the line by number and exact
  bytes (changed meanwhile: nothing removed). The fingerprint shown as the server's comes from the running
  server (sshd reports its public key to init before Ready; carried in `SshdState`), never from a file; when the
  server is not running the `.pub` file is shown, labelled "from the server's last start" (sshd rewrites a missing
  or stale `.pub` at every start). The files stay the truth: the page rewrites
  `sshd.conf` with `sora_ssh::conf::edit` (only `enabled`/`port` change, every other byte kept) and
  `authorized_keys` with `sora_ssh::authorized` (sshd's own line rule), atomically, then asks init to reload.
  **Service control** (`sora_rt::initctl`, init's side `initctl::manager`): init runs sshd inside its one wait
  set and owns a capability channel; holding a write-only duplicate (rights exactly `TRANSFER|WRITE|WAIT`) is
  the authority. The session gets one it may duplicate (the compositor hands it to `services` apps only), test
  boots give one to `/bin/tests`; sshd, its children, the console shell and other apps never get one. A client
  connects (`CONNECT_MAGIC` + its channel end), receives a state snapshot (`SshdState`: phase, port, open
  sessions, refusal reason as a code, the `sshd=` override) at once and after every change (coalesced per
  client: what waits is bounded by the channel's queue, the newest last), and sends `RELOAD_SSHD` (stop, start
  again, backoff reset; reloads during a start or stop are folded into one; a start that has not reported within
  15 s counts as started, so it can be stopped). sshd reports to init on a write-only status channel (`--report`: listening,
  refusal code, logged-in count; numbers only, range-checked, cut off when it floods). init's work per wake-up is
  bounded (connects, messages per client, reports); a client is dropped for its own behaviour (malformed
  messages, a queue still full after 30 s, its end closed) or when init cannot write to it (`LIMIT`, other write
  errors) or wait on it. Finding the handle: a CHANNEL startup handle with exactly those
  rights; indices 0/1 are skipped when they are READ-capable channels (streams). No snapshot within 2 s, or
  PEER_CLOSED: not managed here. Not protected by the capability: any program can write `sshd.conf` and
  `authorized_keys` (everything still runs as root), which applies at the next boot (keys: next connection); the
  capability only gates applying settings now. Removing a key does not end sessions already open with it.
  From the host: `cargo xtask run --ssh --ssh-key FILE.pub`, then `ssh -p 2222 sora@127.0.0.1` (OpenSSH 10
  prints a post-quantum warning: `-o WarnWeakCrypto=no`).

## Build, run, test

```sh
cargo xtask firmware         # once: the WiFi stick's firmware into firmware/ (ADR-056)
cargo xtask build            # build kernel (+ userland + image when they exist)
cargo xtask run              # boot to the desktop in a QEMU window (--kbd fr, --theme light, --tz MIN,
                             # --res 1920x1200, --scale 150,
                             # --no-net, --hostfwd tcp::8080-:80)
cargo xtask run --headless   # serial console only
cargo xtask run --other-disks   # + copies of the tests' disks of other systems (FAT, ext2, ext4, NTFS): see /disks
cargo xtask test             # boot headless, run kernel self-tests then the userspace suite; exit code = pass/fail
cargo xtask fstest           # persistence across reboot + power-cut tests on scratch disk images
cargo xtask disk ls /        # inspect the persistent disk image (target/vibeos/disk.img) from the host
cargo xtask image --check    # UEFI-bootable GPT disk image target/vibeos/<profile>/vibeos.img, re-read + host tools
cargo xtask image --arch x86_64 --check   # UEFI x86_64 disk image target/x86_64/soraos.img (formatted data partition)
cargo xtask e2e              # boot headless, check screen pixels and injected input end to end
cargo xtask e2e --only wallpaper   # the wallpapers on the screen against the same made on the host (three boots)
cargo xtask e2e --only boot   # the boot animation to its end, against the same drawn on the host; what skips it (four boots)
cargo xtask e2e --only sound   # what the guest plays, recorded by QEMU and measured: tones, volume, gaps (two boots)
cargo xtask e2e --only login   # the first account, lock, unlock, sign out, a killed authd, a crashed desktop
cargo xtask e2e --only video   # a film from Files to its end: its pictures on the screen against the host's, its sound
cargo xtask run --sound virtio|hda|none --audio pa   # the sound device, and what plays it on this computer
cargo xtask relay            # the agent's relay on 127.0.0.1:8787 (guest: http://10.0.2.2:8787); keys from the
                             # host's ANTHROPIC_API_KEY / DEEPSEEK_API_KEY; `run --relay` starts it with QEMU
cargo xtask run --agent-key anthropic   # store the key from the host's ANTHROPIC_API_KEY in the data disk's secret
                             # store (the image then holds it in clear); the launcher's Agent calls the API directly
cargo xtask screenshot F.png # boot headless, optionally inject input (--script "move 10 20; click; type hi"), dump a PNG
cargo xtask run --ssh [PORT] --ssh-key FILE.pub   # + sshd, 127.0.0.1:PORT (2222) forwarded; authorizes FILE.pub
                             # in the data disk (target/vibeos/disk.img unless --disk)
cargo xtask e2e --only ssh   # the host's OpenSSH client against the guest's sshd (two boots; skipped without ssh)
cargo test -p sora-gfx       # host unit tests for pure libraries (same for sora-ui, sora-wm, sora-term, sora-proto,
                             # sora-fs, sora-foreign, sora-net, sora-http, sora-json, sora-html, sora-agent, sora-crypto, sora-ssh,
                             # sora-tls, sora-flate, sora-png, sora-jpeg, sora-wallpaper, sora-sound, sora-audio, sora-mp4,
                             # sora-h264, sora-film, sora-archive,
                             # sora-text, sora-splash, sora-intro, sora-r8168, sora-mt7601u, sora-wifi, sora-users; `-p sh` the shell's parser and patterns,
                             # `-p sora-rt` the runtime's pure parts: paths, environment encoding, line editor;
                             # `-p gzip`, `-p tar`, `-p unzip` the tools' options and names)
SORA_ROUNDS=4000 cargo test -p sora-foreign --release --test corrupt   # more volumes damaged at random (SORA_SEED=n);
                             # the volumes are made by other people's tools: libs/foreign/fixtures/make.sh
SORA_VALUES=1 cargo test -p sora-foreign --release --test bits   # every value, not only every bit, of the sector that
                             # says where all of a volume is (minutes)
SORA_IMAGE=disk.img SORA_DIR=/mnt cargo test -p sora-foreign --release --test compare -- --ignored --nocapture
                             # any volume, file by file, against the same one mounted by Linux at /mnt
cargo test -p sora-flate --release -- --ignored      # + 2M mutations, host gzip and python3 zlib both ways, ratio and speed
JPEGS=DIR cargo test -p sora-jpeg --release --test djpeg -- --ignored   # every JPEG of a folder against the host's djpeg,
                             # pixel by pixel (libs/jpeg/tests/make.py makes 1452 kinds with cjpeg)
SOUNDS=DIR cargo test -p sora-audio --release -- --ignored   # every sound of a folder against the host's ffmpeg, sample by
                             # sample
SORA_H264=FILE:OUT cargo test -p sora-h264 --release --test compare   # a stream (Annex B) as raw pictures, to compare with
                             # `ffmpeg -i FILE -f rawvideo`; `SORA_H264_DAMAGE=DIR:ROUNDS --test damaged`: more damage
cargo test -p sora-archive --release -- --ignored    # + 1M mutations, host bsdtar/GNU tar both ways, zip, python3 zip64
cargo test -p sora-crypto --release -- --ignored     # + RFC 7748's 10^6 iterations, python3/ssh-keygen/sshd interop
cargo test -p sora-ssh --release -- --ignored        # + the host's OpenSSH client against the library (MiBs, re-keys)
cargo test -p sora-tls --release -- --ignored --test-threads 1   # + openssl s_server on 127.0.0.1 (each suite and
                             # key type, HRR, KeyUpdate both ways, large transfers, TLS 1.2-only, bad chains) and the
                             # X.509 corpus regenerated live (OpenSSL 3+, python3; throw-away keys under target/)
```

`--arch x86_64` runs `build`, `run`, `screenshot` and `fstest` on the x86_64 port (always UEFI, virtio-pci);
`test` and `e2e` run both architectures unless `--arch` names one. `cargo xtask <cmd> --tcg` forces software emulation; `test --icount on|off`: the guest's clock counts instructions, so a pause of the host is not taken for a slow
kernel (default on for aarch64 with software emulation and one CPU, the only place it works; the watchdog of
sections with IRQs masked, `sync::irqwatch`, then fails the run past 15 ms, elsewhere past 100 ms and logs what is
over 1 ms); `--release` selects the release profile; `--uefi` boots
through EDK2 from the disk image; `--no-rng` boots without virtio-rng (the CSPRNG must fail closed);
`--gpu virtio|ramfb|fb|none` picks the display device (`fb` = `ramfb`; on x86_64 it is a standard VGA card
whose UEFI framebuffer is the display); `--input virtio|ps2|usb` picks the keyboard and pointer (`ps2` is x86_64 only;
`ps2` and `usb` leave out virtio-keyboard and virtio-tablet (`usb` adds an xHCI controller with a
keyboard and a mouse); `e2e` then drives the pointer as a mouse);
`--disk-bus virtio|nvme|sata|usb` says where `run` and `fstest` attach the data disk (`nvme`: as `nvme0n1`,
`sata`: as `sda`, `usb`: as `usb0`, with the `data=` that names it); `--ca-bundle FILE` picks the CA bundle the image's trust
store is built from; `--bus pci` puts the
virtio devices on PCI (`--bus mixed`: some on each bus).
`run`/`build`/`screenshot` ship the production kernel and an image without `/bin/tests`; `test`/`e2e`/`fstest`
(or `--selftest`) use the test configuration: kernel `selftest` feature (self-tests, `gfxdemo`) and `/bin/tests`.
Every QEMU boot gets a virtio-net NIC on QEMU user networking (guest 10.0.2.15, host = 10.0.2.2) unless `--no-net`;
`test` adds a second one on 10.0.3.0/24 and says so with `nics=2`.
Network tests are hermetic: `test` and `e2e` start small servers on the host's 127.0.0.1 (`xtask/src/netserve.rs`:
HTTP routes, TCP/UDP echo, DNS) and pass their ports as `nettest=`; tests needing them say `skipped` without them.
With OpenSSL 3+ on the host, `openssl s_server` peers (`xtask/src/tlsserve.rs`, ports as `tlstest=`) serve HTTPS with
a throw-away CA under `target/tls-test/` that the test image trusts (its `/etc/hosts` maps `tls.test`, `x.wild.test`,
`other.test` to 10.0.2.2). Nothing reaches the Internet or the host's DNS. `/bin/web` and the agent's `fetch` are tested
against netserve's `/web/...` pages (an article, tag soup, a forged end-of-page marker, redirects to loopback and to
another host, a page beyond the body limit, windows-1252, gzip good, truncated, corrupt, fake and expanding, control
characters); the default must refuse 10.0.2.2 itself. The agent's
tests use a scripted fake model server in both wire formats (`xtask/src/fakemodel.rs`, `agenttest=PORT`) and, for the
direct path, the same server behind real TLS 1.3 (`xtask/src/tlsfront.rs`, `agenttls=PORT`: one `openssl s_server
-quiet` per connection as a byte pipe, the guest's `tls.test`); `test` stores fresh fake keys bound to it in the test disk and afterwards checks that
they reached only the front, in their provider's header, and appear in no serial line and no file of the disk but
their records; a second front (`agenttls2=`) is certified by a CA the image does not trust (the test installs it as a
user certificate: no key may reach it), and no request to any fake server may carry the `LEAKMARK` input the tests type
after a key prompt. No test uses a real API key.

The agent (`/bin/agent`, launcher entry "Agent") reaches the model in one of two ways (`sora_agent::config::choose_route`):
**directly** over HTTPS with an API key kept in the protected secret store (`/data/.secrets/anthropic|deepseek`,
format `sora_agent::keystore`: version, provider, origin, key), or through the **relay** on the host, which holds the
keys and forwards over HTTPS with the host's curl. An `endpoint` (agent.conf or `--endpoint`; always `http://`) means
the relay, even with a stored key (the agent then says the key is not used). Otherwise, when the agent holds the
store's capability (only the launcher's Agent entry gives it: compositor -> `/bin/terminal` -> `/bin/agent`, which
keeps it reduced to exactly `SECRETS`, so no child can receive it) and a key is stored for the provider (configured,
implied by the model, else the only stored one, Anthropic if both), it calls the origin stored with the key and
nothing else: `https://api.anthropic.com` (`x-api-key`, `anthropic-version`) or `https://api.deepseek.com`
(`/chat/completions`, `Authorization: Bearer`) unless a custom `https://host[:port]` was stored deliberately.
Certificates are checked against the image's roots only (`/etc/ssl/roots.bin`; never `/data/etc/ssl/certs`, which
any program can write); a 3xx is refused, never followed; no entropy or no clock fails closed. The key is read from
the store per request, copied once into an erasing buffer, and never printed, logged, put in an argument, an
environment or the session file (`status` shows the origin and the first 8 hex digits of its SHA-256; error bodies
are redacted). It gets there by `/key set anthropic|deepseek [https://host[:port]]` in a session (hidden input;
`/key status`, `/key remove`; `agent key ...` on the command line, with the capability only) or from the host:
`cargo xtask run --agent-key anthropic|deepseek [--agent-origin URL]` reads `ANTHROPIC_API_KEY`/`DEEPSEEK_API_KEY`
then and writes the record into the data disk image (which then holds the key **in clear** on the host: xtask sets
the file's mode to 0600; copies and backups carry the key; `xtask disk cat/get/mv` refuse the store; refused with the
test configuration). At the hidden prompt, everything after the line that ends it (a second pasted line, what follows a
Ctrl-C, the rest of a paste split across messages) is erased and dropped until the input has been quiet for 250 ms; a
bracketed paste is taken whole. Without the capability (a terminal, SSH, the serial console) the agent uses the relay.
Not protected: the host's disk image, the running agent's memory, the terminal and compositor the key is typed
through, a **pasted key, which stays in the compositor's clipboard where other GUI apps can read it** (type it, or use
`--agent-key`), fragments of the key a server might echo (`redact` replaces the exact whole key only), a program
writing `agent.conf` (it can switch the agent to a relay: the key is then not used, but the conversation goes
there). The provider comes from `/data/etc/agent.conf` (`provider`, `endpoint`, `model`,
`max_tokens`, `effort`; `fallbacks = on` enables Anthropic's beta server-side refusal fallback, off by default) or,
when unset, from the stored keys or the relay's `GET /status`. Sessions: `/data/agent/sessions/*.jsonl`.

The agent's **`fetch`** tool (`url`, `offset`, `max`, `raw`) reads a web page as text through the same code as
`/bin/web` (`user/web/src/lib.rs`: one GET, `Accept-Encoding: gzip` decoded as it streams, a generic User-Agent, no
cookies, credentials or referrer; 30 s in all, DNS included, 10 s to connect, 5 redirects, 4 MiB of body received and 4
MiB decoded; a damaged gzip body is an error, never a short page; Ctrl-C stops it between steps; http and https with the
system trust store; never the secret store or the direct-HTTPS code). It is `Permission::Network`: every call asks with
the full URL; "always" approves that **origin** (scheme, host, port) for the session; `--yes` does not cover it (with
`-p`, only `--fetch-origin URL` origins are fetched). Every approval question (write, edit, run, fetch, the key store's
confirmations) is answered by a whole line typed after it is shown: `y`/`yes`, `a`/`always`, `n`/`no`, then Enter;
anything else, and any bracketed paste whatever it holds, is refused and the question asked again. Before it is shown,
input typed ahead is dropped and input must be quiet for 250 ms (a paste or a line still arriving is dropped with it).
Addresses are checked where they are connected to, every redirect hop included: loopback, private, CGNAT, link-local,
benchmarking, documentation, multicast, broadcast, reserved and the machine's own addresses are refused unless
agent.conf `fetch_private = ADDR[:PORT], ...` (or `--fetch-private`) lists them, and the relay's configured address and
port never ("this address is not allowed"); numeric host forms other than dotted quads (`2130706433`, `0x7f.1`, `127.1`)
are refused. A redirect to another origin is not followed (so "always" cannot be widened by an open redirect): the
result shows its target inside the frame, as data. The result is framed as untrusted data between `--- BEGIN/END WEB
PAGE <random nonce> ---` lines: outside them only fixed text, numbers and the URL as approved; everything the response
decided (final URL, type, charset, title, text, links, notes, redirect target) is inside. The random nonce is the
boundary (a page does not know it); a neutraliser is a second line that catches the common lookalike markers (whitespace
and dash runs, fullwidth forms, case, the nonce itself) and is not complete (other punctuation between the words, other
scripts' letters, combining accents pass it). Not protected: what the user approves (a URL can carry data out; the
prompt tells the model never to put file contents or secrets in one), a page's content steering the model's answers
(text hidden by CSS classes reaches the model too), a `fetch_private` entry (it allows whatever name resolves to that
address), the relay under another address or name than the configured endpoint, a weak nonce without an entropy source
(then only `http://` is fetched and neutralising is the only defence), and `run`, which with `--yes` can reach the
network with curl or web.

## Conventions

- Rust 2024, `rustfmt` defaults, `cargo clippy` clean. Modules small and named after what they own.
- Errors are values (`Result<T, Error>`); kernel panics only on broken invariants, never on bad user input.
- Log through the kernel `log` macros (`info!`, `warn!`, `debug!`) — never raw UART writes outside the
  console driver.
- Comments explain *why* (hardware quirks, invariants), not what the next line does.
- Keep binaries small: no formatting machinery in hot paths, no generic bloat, check sizes when in doubt.

## Working here as an agent

- Read this file and the code you depend on before writing. Do not re-architect outside your brief;
  if the brief conflicts with reality, say so in your report instead of improvising a redesign.
- Test in QEMU yourself (always with a timeout so a hung guest cannot hang you) under **both HVF and TCG**,
  in the dev and the release profile (`cargo xtask test` and `cargo xtask test --release`): optimized code
  is laid out differently (spills, inlining, timing), and some tests see only that build's behaviour.
- Finish with a short report: what works (and how you verified it), what does not, public APIs others
  will build on, and anything surprising you learned about QEMU/the platform.
