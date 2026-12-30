# SORAOS

An operating system for x86_64 and arm64, written from scratch in Rust — by language models.

![The desktop: terminal, system monitor and calculator](docs/screenshots/desktop.png)

SORAOS is a complete operating system with a graphical desktop, kept small and fast. It runs on
x86_64 and arm64, with drivers for PC hardware, sound and video, read-only access to other systems'
disks, and users with file permissions.

It started from an MIT-licensed arm64 system by DimitriFourny (see [Licence](#licence)), written by
**Claude Opus 5.5** agents under a **Claude Fable 5.2** coordinator, with no code written by hand,
between 30 November and 3 December 2026. SORAOS has been developed on its own since then.

It boots in QEMU and depends on no third-party code: the kernel, the libraries and the programs
use only Rust's `core` and `alloc`. The build tool uses `std`, and has one optional crate that
downloads UEFI firmware (ADR-049).

## How light it is

Measured on 29 December 2026 on the release build of commit `6df685f`. Sizes are of the arm64
build. Boot time and RAM are of the x86_64 build in QEMU with KVM inside WSL2 (nested
virtualisation, Intel Core i7-10700), 1 CPU, 512 MiB of RAM, with `nosplash`.

| | |
|---|---|
| Kernel image (arm64) | 1155 KiB |
| Whole system image, arm64 (50 programs, fonts, CA roots) | 12.8 MiB |
| Kernel entry to the first desktop frame on screen (x86_64, median of 3) | 193 ms |
| RAM in use, idle desktop (x86_64) | 11 MiB |
| RAM in use with terminal, system monitor and calculator open (x86_64) | 24 MiB |
| Third-party crates in the operating system | 0 |
| Lines of Rust | about 339,000 (kernel 53k, libraries 187k, programs 75k, build tool 18k, boot loaders and the rest 6k) |

Nothing polls and nothing spins: idle CPUs sleep in `wfi`, the scheduler is tickless, and
I/O is driven by interrupts and events. The compositor redraws only damaged rectangles.

## What is inside

**Kernel** — a small monolithic kernel with a handle-based object model (processes, threads,
memory objects, channels, files, sockets; rights on every handle).
- Preemptive SMP scheduler with per-CPU run queues, fair-share virtual runtime and work
  stealing.
- Virtual memory with W^X everywhere, a buddy allocator and a slab heap with per-CPU caches.
- arm64 hardware found through the device tree (PL011, GICv2/v3, ARM generic timer, PSCI, PL031);
  x86_64 through ACPI (APIC, TSC, CMOS clock, PS/2).
- virtio (gpu, input, blk, net, rng, sound) over MMIO or PCI, NVMe, SATA (AHCI), USB (xHCI: hubs,
  keyboards, mice, sticks, Ethernet), HD Audio, Realtek Ethernet and a MediaTek WiFi stick.
- Boots by UEFI with its own loader (x86_64 and arm64), or by QEMU `-kernel` (arm64).
- Users, groups and file permissions, checked in the kernel; accounts with Argon2id passwords.

**Storage and network**
- A persistent copy-on-write filesystem, tested with power cuts at random moments.
- FAT, ext2/3/4 and NTFS volumes of other systems, mounted read only.
- An IPv4 stack: Ethernet, ARP, ICMP, UDP, TCP, DHCP, loopback; DNS resolver in userspace.
- Cryptography from scratch, constant time where it matters: SHA-2, HMAC, HKDF, ChaCha20-Poly1305,
  AES-GCM, X25519, Ed25519, ECDSA and RSA verification. Tested against published vectors
  (Wycheproof, NIST CAVP, RFCs).
- A TLS 1.3 client with X.509 path validation, and an SSH-2 server (`ssh` into the guest with
  a stock OpenSSH client).

**Desktop**
- A userspace compositor with shared-memory surfaces and damage tracking; windows that move,
  resize, tile, maximise and minimise; light and dark themes; UI scaling from 100 % to 200 %.
- A 2D graphics library with a TrueType rasteriser, and a widget toolkit on top of it.
- A boot animation of about 2 s, begun by the kernel and finished by the compositor (any key skips it, `nosplash`
  turns it off).
- Apps: Terminal, Files, Editor, Player, Calculator, System Monitor, Settings, About, a widget
  gallery.
- Sound (WAV, FLAC, MP3, AAC) and video (H.264 in MP4), decoded by the system's own libraries.

**Command line**
- A bash-like shell: `if`/`while`/`for`/`case`, functions, `$(...)`, `$((...))`, `[[ ]]`,
  here-documents, pipelines, redirections with a separate error stream, `set -euo pipefail`.
- Tools: `grep`, `sed`, `sort`, `uniq`, `cut`, `tr`, `head`, `tail`, `wc`, `find`, `diff`,
  `patch`, `tar`, `gzip`, `unzip`, `curl`, `wget`, `nc`, `ping`, `host`, `ifconfig` and more.
  Regular expressions run in linear time.
- `web` reads a web page as plain text (no browser).

**An agent inside the OS** — `/bin/agent` is a coding and operations agent that runs in the
guest: it talks to a model over HTTPS (Anthropic or DeepSeek API), reads and edits files,
runs shell commands and fetches web pages, asking before each action. The API key lives in a
protected secret store that no path-taking system call can reach.

## Screenshots

| | |
|---|---|
| ![Launcher](docs/screenshots/launcher.png) | ![Files and the editor, tiled](docs/screenshots/files-editor.png) |
| The launcher | Files and the editor, tiled side by side |
| ![Settings and About](docs/screenshots/settings.png) | ![Desktop](docs/screenshots/desktop.png) |
| Settings and About | Terminal, System Monitor, Calculator |

## Build and run

You need a Unix host (Linux, WSL2 or macOS; the build tool does not compile on Windows itself),
the Rust toolchain (the version is pinned in `rust-toolchain.toml`; `rustup` installs it on first
use) and QEMU (`qemu-system-x86_64`, `qemu-system-aarch64`). QEMU uses KVM or HVF where it can;
add `--tcg` for software emulation.

```sh
cargo xtask run                   # boot to the desktop in a QEMU window (arm64)
cargo xtask run --arch x86_64     # ... the x86_64 build
cargo xtask run --theme light     # ... with the light theme (the default is dark)
cargo xtask run --headless        # serial console only: a shell in your terminal
cargo xtask run --ssh --ssh-key KEY.pub    # an ed25519 public key; then: ssh -p 2222 sora@127.0.0.1
cargo xtask screenshot out.png    # boot headless and save the screen
```

Options worth knowing: `--release`, `--smp N`, `--mem MB`, `--res 1920x1200`, `--scale 150`,
`--kbd fr`, `--uefi`, `--bus pci`. `cargo xtask` without arguments lists everything.

## Tests

```sh
cargo xtask test      # boot headless: kernel self-tests, then the userspace suite
cargo xtask e2e       # boot headless: check screen pixels and injected input end to end
cargo xtask fstest    # persistence across reboots and power cuts
                      # test and e2e run x86_64 and aarch64; --arch picks one
cargo test -p sora-gfx    # host unit tests of a pure library (same for the others)
```

There are about 1,400 host unit tests, about 180 kernel self-tests and 320 userspace tests that run
in the guest, and end-to-end tests that drive the desktop with injected mouse and keyboard input
and compare pixels. All of it is hermetic: the network tests talk to small servers that the
build tool starts on the host's loopback address, and nothing reaches the Internet.

## How it was made

This describes the base SORAOS started from. Its coordinator model never wrote features itself. For each
piece of work it wrote a brief, started one or more Opus agents in their own git worktree, read
their diff, and ran the full matrix in QEMU before merging: HVF and software emulation, debug and
release builds, 1 to 8 CPUs, both boot paths, both virtio buses. Security-sensitive and core
changes (scheduler, memory, cryptography, TLS, SSH, the secret store) went to a second,
independent agent whose job was to break them with tests, and its findings went back to the
author.

In SORAOS, a main session writes each change with its test, a second agent (the *cético*) tries to
break it in a copy and accepts or rejects it, and scripts run the test gates and record every run in
[`docs/mesa/`](docs/mesa). The project's owner approves commits and pushes.

[`CLAUDE.md`](CLAUDE.md) is the contract every agent works from: the hard rules (third-party
crates only by a written decision, stable Rust, no busy-waiting, `unsafe` confined and justified), the
architecture, and what each part guarantees and does not guarantee. It is the best place to
start reading.

## Limits

This is a demonstration, not a product.

- It is developed and tested in QEMU. Several drivers for real hardware (Realtek Ethernet, USB
  Ethernet) have never run on the real chip.
- IPv4 only; TLS 1.3 client only; no web browser.
- Sound is output only. WiFi needs one particular USB stick (MT7601U), open or WPA2 networks only.
- There are accounts and file permissions, but no login screen yet.
- The cryptography follows the constructions of audited libraries and is heavily tested, but
  it has not been audited itself. Do not trust it with real secrets.
- The shell is bash-like, not bash: no arrays, and variables are never split into words.

## Licence

The code is under the [MIT licence](LICENSE), which keeps the copyright notice of the system it
started from. The fonts baked into the image, Lato and Source
Code Pro, are under the SIL Open Font License 1.1 (see `assets/fonts`).
