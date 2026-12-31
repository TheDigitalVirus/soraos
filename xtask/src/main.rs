//! vibeOS build tool: `cargo xtask <build|run|test> [options]`.

mod agentkey;
mod bootx86;
mod consolecheck;
mod disk;
mod e2e;
mod e2e_account;
mod e2e_agent;
mod e2e_apps;
mod e2e_boot;
mod e2e_desktop;
mod e2e_display;
mod e2e_display_fixed;
mod e2e_editor;
mod e2e_files;
mod e2e_login;
mod e2e_net;
mod e2e_netui;
mod e2e_remote;
mod e2e_settings;
mod e2e_sound;
mod e2e_ssh;
mod e2e_terminal;
mod e2e_user;
mod e2e_video;
mod e2e_wallpaper;
mod fakemodel;
mod fat;
mod firmware;
mod fstest;
mod gpt;
mod image;
mod netserve;
mod qemu;
mod qmp;
mod relay;
mod screenshot;
mod ssh;
mod tlsfront;
mod tlsserve;
mod uefi;
mod userland;
mod userx86;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use qemu::{
    Accel, Bus, DiskBus, Display, Gpu, InputDevices, PcDisk, QemuConfig, SoundCard, SoundDevice,
};

const KERNEL_TARGET: &str = "aarch64-unknown-none-softfloat";

/// Build the test configuration: kernel with the `selftest` feature (self-tests, `gfxdemo`),
/// `/bin/tests` in the system image. Set by `test`, `e2e`, `fstest` and `--selftest`; the
/// outputs get their own names (`kernel-selftest.bin`, `system-selftest.img`) so the two
/// configurations never overwrite each other.
static SELFTEST: AtomicBool = AtomicBool::new(false);

pub fn selftest() -> bool {
    SELFTEST.load(Ordering::Relaxed)
}

const USAGE: &str = "\
usage: cargo xtask <command> [options]

commands:
  build                 build the kernel image (target/vibeos/<profile>/kernel.bin) and the
                        system image (system.img)
  image                 build the UEFI-bootable disk image target/vibeos/<profile>/vibeos.img
                        (GPT: FAT32 ESP with EFI/BOOT/BOOTAA64.EFI, the kernel, system.img and
                        cmdline.txt from --append and the desktop options; a blank SORAOS
                        data partition); `--check` re-reads it and runs the host's tools,
                        `--data-mib N` sizes the data partition (default 256);
                        `--arch x86_64` writes target/x86_64/soraos.img instead (always
                        release; EFI/BOOT/BOOTX64.EFI and a formatted data partition)
  run                   build and boot in QEMU (window + serial on stdio)
  test                  build and run the in-kernel self-tests headless (with test disks);
                        `--arch aarch64|x86_64|all` (default all): the aarch64 suite and/or the
                        x86_64 boot gates (`boot-x86`) and suite
  screenshot OUT.png    boot headless, optionally inject input, save the screen
                        (`cargo xtask screenshot --help` for the script syntax)
  e2e                   end-to-end display/input checks: the kernel `gfxdemo` boot mode, the
                        userspace path (`ugfx`: init -> /bin/gfxdemo), then the desktop
                        (compositor + apps), terminal, apps, files, editor, settings,
                        boot (the animation), wallpaper, sound; display (resolution / UI scale); the SSH server against
                        the host's ssh client; `--only kernel|user|desktop|terminal|apps|files|
                        editor|settings|boot|wallpaper|sound|display|net|netui|agent|ssh`
  fstest                persistent filesystem: persistence across reboot, foreign/no disk,
                        power cuts at random moments + host fsck (`--iterations N`,
                        `--bench` for throughput numbers); scratch images only
  relay                 the agent's relay to the model providers on 127.0.0.1:8787 (plain HTTP
                        from the guest, HTTPS upstream through the host's curl; keys from
                        ANTHROPIC_API_KEY / DEEPSEEK_API_KEY; `--port N`, `--upstream URL`)
  firmware              fetch the firmware files devices need (the MT7601U Wi-Fi stick's) into
                        firmware/, checked by SHA-256; images built after carry them
  boot-x86              build the x86_64 UEFI loader (BOOTX64.EFI), boot it in QEMU + OVMF and
                        check the serial log (gate `BOOT x86_64`); `--run` runs the x86_64
                        system instead, with a window and the serial shell (`--help` for
                        options)
  disk <cmd> [args]     inspect/modify the persistent disk image from the host (`vibefs`
                        tool: ls, cat, put, get, fsck, mkfs, ...; `cargo xtask disk help`)

options:
  --arch ARCH           aarch64 or x86_64, for build, run, screenshot and fstest (default
                        aarch64) and e2e (default: both)
  --release             release profile
  --selftest            build/run/screenshot: the test configuration (kernel self-tests and
                        `gfxdemo`, /bin/tests in the image); always on for test, e2e, fstest
  --tcg                 force TCG emulation (default: HVF/KVM when available)
  --headless            run: no window, serial console only
  --smp N               number of CPUs (default 1)
  --mem MB              RAM size in MiB (default 512)
  --gic 2|3             GIC version (default 3; HVF supports only 3)
  --append ARGS         extra kernel command line
  --kbd us|fr           desktop keyboard layout (kernel cmdline `kbd=`)
  --theme light|dark    desktop theme (`theme=`)
  --swcursor            desktop draws the pointer itself (visible in screenshots)
  --res WxH             screen resolution: the virtio-gpu boots in this mode (default
                        1280x800) and it wins over a resolution saved in the desktop
                        preferences (`res=`)
  --scale PCT           desktop UI scale: 100, 125, 150, 175 or 200 (`scale=`; it must
                        leave at least 800x480 logical pixels, else it is lowered)
  --uefi                run/test/e2e/screenshot: boot EDK2 from the disk image (like `image`)
                        instead of -kernel/-initrd (combine with --gpu ramfb for the GOP
                        framebuffer path)
  --gpu virtio|ramfb|fb|none
                        display device (default virtio): `ramfb` is a plain framebuffer
                        (no hardware cursor; the desktop draws the pointer), `none` boots
                        to the serial shell without a display
  --input virtio|ps2|usb
                        keyboard and pointer (default virtio); with no virtio input device:
                        `ps2` (x86_64) the machine's own, `usb` a keyboard and mouse on xHCI
  --bus mmio|pci|mixed  where the virtio devices sit (default mmio): `pci` uses the
                        virtio-*-pci devices on the PCIe host bridge (the rng behind a
                        root port), `mixed` puts some on each bus; combines with --uefi
                        and --gpu
  --tz MINUTES          desktop time zone, minutes east of UTC (`tz=`; without it `run`
                        passes the host's offset as `hosttz=`, a default the zone saved
                        in /data/etc/desktop.conf overrides)
  --disk FILE           attach FILE as a virtio-blk disk (created, 64 MiB, if missing);
                        `run` attaches target/vibeos/disk.img (256 MiB, mounted at /data)
                        by default
  --disk-bus virtio|nvme|sata|usb
                        where that disk is attached (default virtio): `nvme` makes it the
                        NVMe disk `nvme0n1`, `sata` the SATA disk `sda`, `usb` the stick
                        `usb0`, with a `data=` that names it (run and fstest)
  --no-disk             run: boot without the default disk
  --other-disks         attach copies of the disks of other systems the tests use (FAT, ext2,
                        ext4 and NTFS volumes): the guest shows them, read only, in /disks
  --no-net              no network card (default: virtio-net on QEMU user networking, so
                        the guest has 10.0.2.15 by DHCP, the host is 10.0.2.2)
  --no-rng              no virtio-rng entropy device: the kernel CSPRNG must fail closed
  --ca-bundle FILE      build: the PEM CA bundle the image's trust store (/etc/ssl/roots.bin)
                        is made from (default: the host's, e.g. /etc/ssl/cert.pem)
                        (`test` adds `norng` to the command line so the suite expects it)
  --sound virtio|hda|none
                        run, test, screenshot: the sound device (default for run and test:
                        `hda`, an Intel HD Audio controller, on x86_64 and `virtio` on
                        aarch64; else none)
  --audio DRIVER        what plays it on this computer: a QEMU driver, such as `pa`,
                        `pipewire`, `dsound` or `wav,path=out.wav` (default: the first that
                        should work; test: `none`)
  --hostfwd RULE        run: forward a host port to the guest (QEMU syntax, repeatable),
                        e.g. --hostfwd tcp::8080-:80
  --relay               run: also start the agent's relay (`cargo xtask relay`) on 127.0.0.1:8787
  --ssh [PORT]          run: start the SSH server (`sshd=22`) and forward 127.0.0.1:PORT
                        (default 2222) to it: `ssh -p 2222 sora@127.0.0.1`
  --ssh-key FILE.pub    run: authorize the ssh-ed25519 key(s) of FILE.pub in the data disk
                        (/data/etc/ssh/authorized_keys; a blank disk is formatted first)
  --agent-key PROVIDER  run: store the agent's API key (anthropic|deepseek) in the data disk's
                        protected secret store (/data/.secrets), read from the host's
                        ANTHROPIC_API_KEY / DEEPSEEK_API_KEY now; the agent started from the
                        launcher then calls the provider directly over HTTPS (no relay).
                        The disk image FILE then holds the key in clear (run only)
  --agent-origin URL    run, with --agent-key: send that key only to this https://host[:port]
                        instead of the provider's own API
  --timeout SECS        kill QEMU after SECS (test default 120, 360 with software emulation)
  --icount on|off       test, aarch64: the guest's clock counts instructions, so a pause of this
                        computer is not taken for a slow guest. On by default with software
                        emulation and one CPU, and only possible there
  --qemu-log FILE       TCG: log interrupts and guest errors to FILE
  -- ARGS...            extra raw QEMU arguments
";

#[derive(Clone)]
struct Opts {
    release: bool,
    tcg: bool,
    headless: bool,
    smp: u32,
    mem_mb: u32,
    gic: u32,
    append: String,
    timeout: Option<u64>,
    qemu_log: Option<String>,
    /// `test --icount`: asked for, refused, or (`None`) left to [`use_icount`].
    icount: Option<bool>,
    extra: Vec<String>,
    disk: Option<String>,
    disk_bus: DiskBus,
    no_disk: bool,
    other_disks: bool,
    /// Desktop boot options (`kbd=fr`, `theme=dark`, ...), appended to the command line.
    desktop: Vec<String>,
    tz_given: bool,
    /// virtio-gpu boot mode (`--res`).
    screen: (u32, u32),
    gpu: Gpu,
    input: InputDevices,
    uefi: bool,
    /// No virtio-net NIC.
    no_net: bool,
    /// No virtio-rng.
    no_rng: bool,
    /// `--bus`: where the virtio devices sit.
    bus: Bus,
    /// `--sound`: a device, or `Some(None)` for none; and `--audio`.
    sound: Option<Option<SoundDevice>>,
    audio: Option<String>,
    /// `run`: QEMU `hostfwd` rules (`tcp::8080-:80`).
    hostfwd: Vec<String>,
    /// `run`: start the agent's relay alongside QEMU.
    relay: bool,
    /// `run --ssh`: host port forwarded to the guest's sshd.
    ssh: Option<u16>,
    /// `run --ssh-key`: a public key file to authorize.
    ssh_key: Option<String>,
    /// `run --agent-key`: the provider whose key to store from the host's environment.
    agent_key: Option<String>,
    /// `run --agent-origin`: where that key may be sent (default: the provider's API).
    agent_origin: Option<String>,
    /// `--arch x86_64`: boot the x86_64 port (default: aarch64). `test` takes `--arch` itself.
    x86: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        release: false,
        tcg: false,
        headless: false,
        smp: 1,
        mem_mb: 512,
        gic: 3,
        append: String::new(),
        timeout: None,
        qemu_log: None,
        icount: None,
        extra: Vec::new(),
        disk: None,
        disk_bus: DiskBus::Virtio,
        no_disk: false,
        other_disks: false,
        desktop: Vec::new(),
        tz_given: false,
        screen: qemu::SCREEN,
        gpu: Gpu::Virtio,
        input: InputDevices::Virtio,
        uefi: false,
        no_net: false,
        no_rng: false,
        bus: Bus::Mmio,
        sound: None,
        audio: None,
        hostfwd: Vec::new(),
        relay: false,
        ssh: None,
        ssh_key: None,
        agent_key: None,
        agent_origin: None,
        x86: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--release" => o.release = true,
            "--arch" => {
                o.x86 = match val("--arch")?.as_str() {
                    "aarch64" | "arm64" => false,
                    "x86_64" | "x64" => true,
                    v => return Err(format!("bad --arch {v} (aarch64 or x86_64)")),
                }
            }
            "--selftest" => SELFTEST.store(true, Ordering::Relaxed),
            "--tcg" => o.tcg = true,
            "--headless" => o.headless = true,
            "--smp" => o.smp = val("--smp")?.parse().map_err(|_| "bad --smp")?,
            "--mem" => o.mem_mb = val("--mem")?.parse().map_err(|_| "bad --mem")?,
            "--gic" => o.gic = val("--gic")?.parse().map_err(|_| "bad --gic")?,
            "--append" => o.append = val("--append")?,
            "--timeout" => {
                o.timeout = Some(val("--timeout")?.parse().map_err(|_| "bad --timeout")?)
            }
            "--qemu-log" => o.qemu_log = Some(val("--qemu-log")?),
            "--disk" => o.disk = Some(val("--disk")?),
            "--disk-bus" => {
                let v = val("--disk-bus")?;
                o.disk_bus = DiskBus::parse(&v)
                    .ok_or_else(|| format!("bad --disk-bus {v} (virtio, nvme, sata or usb)"))?;
            }
            "--gpu" => {
                let v = val("--gpu")?;
                o.gpu = Gpu::parse(&v)
                    .ok_or_else(|| format!("bad --gpu {v} (virtio, ramfb, fb or none)"))?;
            }
            "--input" => {
                let v = val("--input")?;
                o.input = InputDevices::parse(&v)
                    .ok_or_else(|| format!("bad --input {v} (virtio, ps2 or usb)"))?;
            }
            "--no-disk" => o.no_disk = true,
            "--other-disks" => o.other_disks = true,
            "--uefi" => o.uefi = true,
            "--no-net" => o.no_net = true,
            "--no-rng" => o.no_rng = true,
            "--ca-bundle" => {
                let v = val("--ca-bundle")?;
                if !Path::new(&v).is_file() {
                    return Err(format!("--ca-bundle {v}: no such file"));
                }
                let _ = tlsserve::CA_BUNDLE.set(v);
            }
            "--bus" => {
                let v = val("--bus")?;
                o.bus =
                    Bus::parse(&v).ok_or_else(|| format!("bad --bus {v} (mmio, pci or mixed)"))?;
            }
            "--sound" => {
                let v = val("--sound")?;
                let device = SoundDevice::parse(&v);
                if device.is_none() && v != "none" {
                    return Err(format!("bad --sound {v} (virtio, hda or none)"));
                }
                o.sound = Some(device);
            }
            "--audio" => o.audio = Some(val("--audio")?),
            "--hostfwd" => o.hostfwd.push(val("--hostfwd")?),
            "--relay" => o.relay = true,
            "--ssh" => {
                // An optional port.
                let port = it.clone().next().and_then(|v| v.parse::<u16>().ok());
                if port.is_some() {
                    it.next();
                }
                o.ssh = Some(port.filter(|&p| p != 0).unwrap_or(ssh::DEFAULT_PORT));
            }
            "--ssh-key" => o.ssh_key = Some(val("--ssh-key")?),
            "--agent-key" => o.agent_key = Some(val("--agent-key")?),
            "--agent-origin" => o.agent_origin = Some(val("--agent-origin")?),
            "--kbd" => o.desktop.push(format!("kbd={}", val("--kbd")?)),
            "--theme" => o.desktop.push(format!("theme={}", val("--theme")?)),
            "--swcursor" => o.desktop.push("swcursor".into()),
            "--res" => {
                let v = val("--res")?;
                o.screen = parse_res(&v).ok_or_else(|| format!("bad --res {v} (WIDTHxHEIGHT)"))?;
                o.desktop.push(format!("res={}x{}", o.screen.0, o.screen.1));
            }
            "--scale" => {
                let v = val("--scale")?;
                if !["100", "125", "150", "175", "200"].contains(&v.as_str()) {
                    return Err(format!("bad --scale {v} (100, 125, 150, 175 or 200)"));
                }
                o.desktop.push(format!("scale={v}"));
            }
            "--tz" => {
                let v: i32 = val("--tz")?.parse().map_err(|_| "bad --tz")?;
                o.desktop.push(format!("tz={v}"));
                o.tz_given = true;
            }
            "--" => {
                o.extra.extend(it.by_ref().cloned());
            }
            other => return Err(format!("unknown option '{other}'")),
        }
    }
    Ok(o)
}

/// `"1920x1200"` within what virtio-gpu and the desktop accept (320x240 ..= 4096x4096).
fn parse_res(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h): (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((320..=4096).contains(&w) && (240..=4096).contains(&h)).then_some((w, h))
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn profile(o: &Opts) -> &'static str {
    if o.release { "release" } else { "debug" }
}

/// Builds the kernel and returns the path of the bootable image.
fn build(o: &Opts) -> Result<PathBuf, String> {
    let root = root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.current_dir(&root)
        .args(["build", "-p", "sora-kernel", "--target", KERNEL_TARGET]);
    if o.release {
        cmd.arg("--release");
    }
    if selftest() {
        cmd.args(["--features", "selftest"]);
    }
    let st = cmd.status().map_err(|e| format!("cargo: {e}"))?;
    if !st.success() {
        return Err("kernel build failed".into());
    }
    let elf_path = root
        .join("target")
        .join(KERNEL_TARGET)
        .join(profile(o))
        .join("sora-kernel");
    let elf = std::fs::read(&elf_path).map_err(|e| format!("{}: {e}", elf_path.display()))?;
    let flat = image::elf_to_flat(&elf)?;
    let out_dir = root.join("target").join("vibeos").join(profile(o));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let out = out_dir.join(if selftest() {
        "kernel-selftest.bin"
    } else {
        "kernel.bin"
    });
    std::fs::write(&out, &flat).map_err(|e| e.to_string())?;
    userland::build(&root, o.release)?;
    eprintln!(
        "xtask: kernel image {} ({} KiB)",
        out.display(),
        flat.len().div_ceil(1024)
    );
    Ok(out)
}

/// Builds the UEFI loader (always optimised: it is small and runs once per boot).
fn build_loader() -> Result<Vec<u8>, String> {
    let root = root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let st = Command::new(cargo)
        .current_dir(&root)
        .args([
            "build",
            "-p",
            "sora-efi",
            "--bin",
            "sora-efi",
            "--target",
            "aarch64-unknown-uefi",
            "--release",
        ])
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !st.success() {
        return Err("UEFI loader build failed".into());
    }
    let p = root.join("target/aarch64-unknown-uefi/release/sora-efi.efi");
    std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes the bootable disk image for `kernel` + the system image with `cmdline`.
fn write_uefi_image(
    o: &Opts,
    kernel: &Path,
    cmdline: &str,
    out: &Path,
    data_mib: u64,
) -> Result<(), String> {
    let loader = build_loader()?;
    let kernel = std::fs::read(kernel).map_err(|e| format!("{}: {e}", kernel.display()))?;
    let sys_path = userland::image_path(&root(), o.release);
    let system = std::fs::read(&sys_path).map_err(|e| format!("{}: {e}", sys_path.display()))?;
    let c = uefi::Contents {
        loader: &loader,
        kernel: &kernel,
        system: &system,
        cmdline,
    };
    let used = uefi::write_image(out, &c, data_mib)?;
    eprintln!(
        "xtask: UEFI disk image {} (loader {} KiB, ESP {} KiB used of {} MiB, data partition {} MiB)",
        out.display(),
        loader.len().div_ceil(1024),
        used / 1024,
        uefi::ESP_MIB,
        data_mib
    );
    Ok(())
}

/// The command line options and desktop settings joined (what `-append` or cmdline.txt get).
fn cmdline(o: &Opts, append: &str) -> String {
    let mut cmdline = append.to_string();
    for a in std::iter::once(&o.append).chain(&o.desktop) {
        if a.is_empty() {
            continue;
        }
        if !cmdline.is_empty() {
            cmdline.push(' ');
        }
        cmdline.push_str(a);
    }
    cmdline
}

/// `cargo xtask image [--arch A] [--check] [--data-mib N]`.
fn image_cmd(args: &[String]) -> Result<ExitCode, String> {
    let mut check = false;
    let mut data_mib = uefi::DATA_MIB;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--check" => check = true,
            "--data-mib" => {
                data_mib = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&v| v >= 16)
                    .ok_or("--data-mib needs a size in MiB (>= 16)")?
            }
            _ => rest.push(a.clone()),
        }
    }
    let o = parse(&rest)?;
    if o.x86 {
        bootx86::image(data_mib, check, &o.append)?;
        return Ok(ExitCode::SUCCESS);
    }
    let kernel = build(&o)?;
    let out = kernel.with_file_name(if selftest() {
        "vibeos-selftest.img"
    } else {
        "vibeos.img"
    });
    let cmd = cmdline(&o, "");
    write_uefi_image(&o, &kernel, &cmd, &out, data_mib)?;
    if check {
        let c = uefi::Contents {
            loader: &build_loader()?,
            kernel: &std::fs::read(&kernel).map_err(|e| e.to_string())?,
            system: &std::fs::read(userland::image_path(&root(), o.release))
                .map_err(|e| e.to_string())?,
            cmdline: &cmd,
        };
        uefi::verify_image(&out, &c)?;
        eprintln!("xtask: image re-read: GPT (both copies) and every ESP file match");
        for n in uefi::host_check(&out)? {
            eprintln!("xtask: {n}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn qemu_config(o: &Opts, kernel: PathBuf, display: Display, append: &str) -> QemuConfig {
    let accel = if o.tcg { Accel::Tcg } else { Accel::detect() };
    let mut extra = Vec::new();
    if let Some(log) = &o.qemu_log {
        extra.extend([
            "-d".into(),
            "int,guest_errors,unimp".into(),
            "-D".into(),
            log.clone(),
        ]);
    }
    extra.extend(o.extra.iter().cloned());
    let mut cmdline = cmdline(o, append);
    let user_disks: Vec<_> = o
        .disk
        .iter()
        .filter_map(|d| {
            disk::user_drive(d)
                .map_err(|e| eprintln!("xtask: {e}"))
                .ok()
        })
        .collect();
    let (drives, mut pc_disks) = match o.disk_bus {
        DiskBus::Virtio => (user_disks, Vec::new()),
        bus => {
            // A blank disk of these is only formatted when the command line names it.
            if !user_disks.is_empty() && !cmdline.split(' ').any(|a| a.starts_with("data=")) {
                cmdline.push_str(&format!(" data={}", bus.first()));
            }
            let disks = user_disks.into_iter().map(|d| PcDisk::data(d, bus));
            (Vec::new(), disks.collect())
        }
    };
    if o.other_disks {
        match disk::other_disks(&root().join("target").join("vibeos")) {
            Ok(d) => pc_disks.extend(d),
            Err(e) => eprintln!("xtask: --other-disks: {e}"),
        }
    }
    let uefi = o.uefi.then(|| {
        let dir = kernel.parent().unwrap_or(Path::new("."));
        let (disk, vars) = if selftest() {
            ("uefi-boot-selftest.img", "uefi-vars-selftest.fd")
        } else {
            ("uefi-boot.img", "uefi-vars.fd")
        };
        let (disk, vars) = (dir.join(disk), dir.join(vars));
        let r = uefi::firmware().and_then(|(code, tmpl)| {
            // A fresh variable store each boot: no boot entries left over from earlier runs.
            std::fs::copy(&tmpl, &vars).map_err(|e| format!("{}: {e}", vars.display()))?;
            write_uefi_image(o, &kernel, &cmdline, &disk, 64)?;
            Ok(qemu::UefiBoot { code, vars, disk })
        });
        r.unwrap_or_else(|e| {
            eprintln!("xtask: --uefi: {e}");
            std::process::exit(1)
        })
    });
    QemuConfig {
        kernel,
        initrd: Some(userland::image_path(&root(), o.release)).filter(|p| p.exists()),
        append: cmdline,
        accel,
        icount: false,
        smp: o.smp,
        mem_mb: o.mem_mb,
        display,
        gic: o.gic,
        extra,
        drives,
        pc_disks,
        screen: o.screen,
        gpu: o.gpu,
        input: o.input,
        usb_extra: false,
        uefi,
        net: (!o.no_net).then(|| o.hostfwd.clone()),
        second_nic: false,
        bus: o.bus,
        rng: !o.no_rng,
        sound: o.sound.flatten().map(|device| SoundCard {
            device,
            host: o.audio.clone().unwrap_or_else(|| {
                let qemu = format!("qemu-system-{}", arch_name(o.x86));
                qemu::host_sound(&qemu).into()
            }),
        }),
    }
}

/// A QEMU ready to start, for `run`, `screenshot`, `e2e` and `fstest`.
pub(crate) struct Machine {
    pub(crate) command: Command,
    pub(crate) accel: Accel,
    pub(crate) smp: u32,
}

/// What one architecture boots, built once for as many machines as wanted.
pub(crate) enum Target {
    Aarch64(PathBuf),
    X86(bootx86::Suite),
}

impl Target {
    pub(crate) fn build(o: &Opts) -> Result<Target, String> {
        if !o.x86 {
            if o.input == InputDevices::Ps2 {
                return Err("--input ps2 is x86_64's: aarch64 `virt` has no i8042".into());
            }
            return build(o).map(Target::Aarch64);
        }
        if o.uefi {
            return Err("--uefi is aarch64's: x86_64 always boots through UEFI".into());
        }
        bootx86::Suite::build(o.release).map(Target::X86)
    }

    /// The QEMU that boots this as `o` asks, with `append` on the kernel's command line and
    /// whatever `adjust` changes in the configuration.
    pub(crate) fn machine(
        &self,
        o: &Opts,
        display: Display,
        append: &str,
        adjust: impl FnOnce(&mut QemuConfig),
    ) -> Result<Machine, String> {
        match self {
            Target::Aarch64(kernel) => {
                let mut cfg = qemu_config(o, kernel.clone(), display, append);
                adjust(&mut cfg);
                Ok(Machine {
                    command: cfg.command(),
                    accel: cfg.accel,
                    smp: cfg.smp,
                })
            }
            Target::X86(suite) => {
                let mut append = append.to_string();
                // The desktop's mode, whatever size QEMU's window reports to the device.
                if display == Display::Window && !o.desktop.iter().any(|a| a.starts_with("res=")) {
                    append.push_str(&format!(" res={}x{}", o.screen.0, o.screen.1));
                }
                let mut cfg = qemu_config(o, PathBuf::new(), display, &append);
                adjust(&mut cfg);
                let (command, kvm) = suite.qemu(&cfg, o.tcg)?;
                Ok(Machine {
                    command,
                    accel: if kvm { Accel::Kvm } else { Accel::Tcg },
                    smp: cfg.smp,
                })
            }
        }
    }
}

/// The host's current offset from UTC in minutes (`date +%z`), if it can be read.
fn host_utc_offset() -> Option<i32> {
    let out = Command::new("date").arg("+%z").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let (sign, digits) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, &s[..]),
    };
    if digits.len() != 4 {
        return None;
    }
    let h: i32 = digits[..2].parse().ok()?;
    let m: i32 = digits[2..].parse().ok()?;
    Some(sign * (h * 60 + m))
}

fn run(o: &Opts) -> Result<ExitCode, String> {
    let mut o = o.clone();
    if !o.tz_given
        && let Some(tz) = host_utc_offset()
    {
        // A default only: the zone saved in the desktop preferences wins over it.
        o.desktop.push(format!("hosttz={tz}"));
    }
    if o.disk.is_none() && !o.no_disk {
        o.disk = Some(disk::default_drive()?.path.display().to_string());
    }
    if o.sound.is_none() {
        o.sound = Some(Some(if o.x86 {
            SoundDevice::Hda
        } else {
            SoundDevice::Virtio
        }));
    }
    if let Some(port) = o.ssh {
        let (arg, fwd) = ssh::boot_options(port);
        o.desktop.push(arg);
        o.hostfwd.push(fwd);
        eprintln!("xtask: SSH server on 127.0.0.1:{port}: ssh -p {port} sora@127.0.0.1");
    }
    if let Some(key) = &o.ssh_key {
        let disk = o.disk.as_ref().ok_or("--ssh-key needs a data disk")?;
        disk::user_drive(disk)?;
        ssh::authorize_key(Path::new(disk), Path::new(key))?;
    } else if o.ssh.is_some() {
        eprintln!("xtask: (authorize a key once with --ssh-key FILE.pub)");
    }
    if let Some(p) = &o.agent_key {
        let p = sora_agent::ProviderId::parse(p)
            .filter(|_| p == "anthropic" || p == "deepseek")
            .ok_or("--agent-key takes anthropic or deepseek")?;
        let disk = o.disk.as_ref().ok_or("--agent-key needs a data disk")?;
        disk::user_drive(disk)?;
        let var = agentkey::env_var(p);
        // The host's variable, read here and now; QEMU's environment never has it.
        let line = agentkey::store_from_env(
            Path::new(disk),
            64 << 20,
            p,
            o.agent_origin.as_deref(),
            var,
            &|v| std::env::var_os(v),
        )?;
        eprintln!("{line}");
    } else if o.agent_origin.is_some() {
        return Err("--agent-origin goes with --agent-key".into());
    }
    let o = &o;
    if o.relay {
        start_relay();
    }
    let display = if o.headless {
        Display::Headless
    } else {
        Display::Window
    };
    let mut machine = Target::build(o)?.machine(o, display, "", |_| {})?;
    eprintln!(
        "xtask: {} with {:?}, {} CPU(s), {} MiB",
        arch_name(o.x86),
        machine.accel,
        machine.smp,
        o.mem_mb
    );
    let mut child = machine
        .command
        .spawn()
        .map_err(|e| format!("qemu-system-{}: {e}", arch_name(o.x86)))?;
    let deadline = o.timeout.map(|s| Instant::now() + Duration::from_secs(s));
    loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(if st.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("\nxtask: timeout, QEMU killed");
            return Ok(ExitCode::SUCCESS);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn arch_name(x86: bool) -> &'static str {
    if x86 { "x86_64" } else { "aarch64" }
}

/// `run --relay`: the relay in this process, for as long as QEMU runs.
fn start_relay() {
    if let Err(e) = relay::check_curl() {
        eprintln!("xtask: {e}; continuing without the relay");
        return;
    }
    let cfg = relay::Config {
        anthropic: Some(relay::Route::anthropic(None)),
        deepseek: Some(relay::Route::deepseek(None)),
        body_max: 32 << 20,
        log: true,
    };
    relay::announce(&cfg);
    match relay::start(relay::DEFAULT_PORT, cfg) {
        Ok(p) => {
            eprintln!("xtask: relay on 127.0.0.1:{p} (the guest's agent uses http://10.0.2.2:{p})")
        }
        Err(e) => eprintln!("xtask: {e} (another relay running?); continuing"),
    }
}

/// The test suite (kernel self-tests, then `/bin/tests`) on one architecture; true if it
/// passed. The host side (peers, disks, command line, verdict) is the same for both.
fn test(o: &Opts, arch: Arch) -> Result<bool, String> {
    let (x86, kernel, o) = match arch {
        Arch::X86_64 => {
            let suite = bootx86::Suite::build(o.release)?;
            // `--uefi` is aarch64's: x86_64 always boots through our loader.
            let o = Opts {
                uefi: false,
                ..o.clone()
            };
            (Some(suite), PathBuf::new(), o)
        }
        _ => (None, build(o)?, o.clone()),
    };
    let o = &o;
    // Hermetic peers for the network tests (host loopback only), unless there is no NIC.
    let servers = if o.no_net {
        None
    } else {
        Some(netserve::Servers::start()?)
    };
    // The fake model server for the agent's tests (host loopback only).
    let model = if o.no_net {
        None
    } else {
        Some(fakemodel::FakeModel::start()?)
    };
    // TLS peers (openssl s_server on the host loopback), when OpenSSL 3+ is there.
    let mut tls_servers = match &servers {
        Some(s) => tlsserve::TlsServers::start(&root(), s.http)?,
        None => None,
    };
    // The agent's direct path: the fake model behind real TLS (when OpenSSL 3+ is there).
    let front = match &model {
        Some(m) => tlsfront::TlsFront::start(&root(), m.port)?,
        None => None,
    };
    // A second front whose CA is not in the image's trust store (the test puts that CA in
    // /data/etc/ssl/certs: a key must still not be sent there).
    let front2 = match (&model, &front) {
        (Some(m), Some(_)) => tlsfront::TlsFront::start_with(&root(), m.port, "untrusted")?,
        _ => None,
    };
    // `--append utest=FILTER` runs only those tests (init takes the first `utest`).
    let mut append = String::from(if o.append.contains("utest=") {
        "test data=vdc otherdisks tz=-180"
    } else {
        "test utest data=vdc otherdisks tz=-180"
    });
    if o.no_rng {
        append.push_str(" norng");
    }
    if let Some(s) = &servers {
        append.push(' ');
        append.push_str(&s.cmdline());
    }
    if let Some(t) = &tls_servers {
        append.push(' ');
        append.push_str(&t.cmdline());
    }
    if let Some(m) = &model {
        append.push(' ');
        append.push_str(&m.cmdline());
    }
    if let Some(f) = &front {
        append.push(' ');
        append.push_str(&f.cmdline("agenttls"));
    }
    if let Some(f) = &front2 {
        append.push(' ');
        append.push_str(&f.cmdline("agenttls2"));
    }
    // A sound device that nobody hears, as the machines of each kind have one.
    let sound = o.sound.unwrap_or(Some(match arch {
        Arch::X86_64 => SoundDevice::Hda,
        _ => SoundDevice::Virtio,
    }));
    if sound.is_some() {
        append.push_str(" sound");
    }
    let o = &Opts {
        sound: Some(sound),
        audio: Some(o.audio.clone().unwrap_or("none".into())),
        ..o.clone()
    };
    if !o.no_net {
        append.push_str(" nics=3");
    }
    let mut cfg = qemu_config(o, kernel, Display::Headless, &append);
    cfg.icount = use_icount(o.icount, x86.is_some(), cfg.accel, cfg.smp)?;
    // Only by that clock is a long section with interrupts masked surely the kernel's own doing
    // (`sync::irqwatch`): a tight bound there, the kernel's loose one elsewhere.
    if cfg.icount && !o.append.contains("irqoff=") {
        cfg.append.push_str(" irqoff=15000");
    }
    cfg.second_nic = !o.no_net;
    let drives = disk::test_drives()?;
    // Fake keys for this run in the test disk's secret store, bound to the front (or to a
    // port where nothing listens): the agent's direct-path tests use them, the scans below
    // look for them.
    let (key_a, key_d) = tlsfront::fake_keys()?;
    let test_fs = drives[2].path.clone();
    let origin = front
        .as_ref()
        .map_or_else(|| String::from("https://tls.test:1"), |f| f.origin());
    let origin = sora_agent::keystore::Origin::parse(&origin).map_err(|e| e.to_string())?;
    for (p, k) in [
        (sora_agent::ProviderId::Anthropic, &key_a),
        (sora_agent::ProviderId::DeepSeek, &key_d),
    ] {
        agentkey::store_record(&test_fs, 0, p, &origin, k.as_bytes())?;
    }
    // The second front's CA, for the guest to install as a user certificate.
    if front2.is_some()
        && let Some(certs) = tlsserve::test_certs(&root())
    {
        let pem = std::fs::read(certs.join("untrusted.chain.pem")).map_err(|e| e.to_string())?;
        let mut fs = sora_fs::host::open_image(&test_fs, false)?;
        ssh::write_file(&mut fs, "/agenttest-ca2.pem", &pem)?;
        fs.sync().map_err(|e| e.to_string())?;
    }
    cfg.drives.splice(0..0, drives);
    let dir = root().join("target").join("vibeos");
    cfg.pc_disks = disk::test_pc_disks(&dir)?;
    cfg.pc_disks.extend(disk::other_disks(&dir)?);
    cfg.usb_extra = true;
    let (mut command, qemu_name, accel, machine) = match &x86 {
        Some(suite) => {
            let (command, kvm) = suite.qemu(&cfg, o.tcg)?;
            let accel = if kvm { Accel::Kvm } else { Accel::Tcg };
            (command, "qemu-system-x86_64", accel, String::from("q35"))
        }
        None => (
            cfg.command(),
            "qemu-system-aarch64",
            cfg.accel,
            format!("GICv{}", cfg.gic),
        ),
    };
    let arch_name = if x86.is_some() { "x86_64" } else { "aarch64" };
    // The limit only bounds a hung guest, it measures nothing: generous, since the suite takes about
    // 4 minutes under software emulation on a two-CPU host (and several times its usual time with
    // tens of GiB of RAM to set up).
    // x86_64 adds the firmware's start and the loader reading the system image.
    let default_secs = match (accel, &x86) {
        (Accel::Tcg, Some(_)) => 420,
        (Accel::Tcg, None) => 360,
        (_, Some(_)) => 180,
        (_, None) => 120,
    };
    let timeout = Duration::from_secs(o.timeout.unwrap_or(default_secs));
    eprintln!(
        "xtask: testing {arch_name} with {accel:?}{}, {} CPU(s), {machine}, timeout {}s",
        if cfg.icount { " (icount)" } else { "" },
        cfg.smp,
        timeout.as_secs()
    );
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{qemu_name}: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n') {
            match line {
                Ok(l) => {
                    if tx
                        .send(
                            String::from_utf8_lossy(&l)
                                .trim_end_matches('\r')
                                .to_string(),
                        )
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let start = Instant::now();
    let deadline = start + timeout;
    let mut verdict: Option<bool> = None;
    let mut out = std::io::stdout();
    let mut lines: Vec<String> = Vec::new();
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(line) => {
                // The x86_64 firmware colours and clears the terminal.
                let line = if x86.is_some() {
                    bootx86::clean(&line)
                } else {
                    line
                };
                let _ = writeln!(out, "{line}");
                lines.push(line.clone());
                if line.contains("VIBEOS-TEST: PASS") && verdict.is_none() {
                    verdict = Some(true);
                } else if line.contains("VIBEOS-TEST: FAIL")
                    || line.contains("VIBEOS-PANIC")
                    || line.starts_with("boot: FAILED")
                {
                    verdict = Some(false);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break, // QEMU exited
        }
    }
    // Give QEMU a moment to power off by itself, then make sure it is gone.
    let grace = Instant::now() + Duration::from_secs(if x86.is_some() { 20 } else { 5 });
    while child.try_wait().map_err(|e| e.to_string())?.is_none() && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(20));
    }
    // On x86_64 the power off is the kernel's own ACPI code: a guest still there failed it.
    if x86.is_some()
        && verdict == Some(true)
        && child.try_wait().map_err(|e| e.to_string())?.is_none()
    {
        eprintln!("xtask: the machine did not power off after the suite");
        verdict = Some(false);
    }
    let _ = child.kill();
    let _ = child.wait();
    let secs = start.elapsed().as_secs_f64();
    // A TLS peer that died refuses every later connection: say so next to the failure.
    if let Some(t) = &mut tls_servers {
        for e in t.exited() {
            eprintln!("xtask: {e}");
        }
    }
    // The fake keys: nowhere in the log or on the disk (the store excepted), sent only to the
    // TLS front in their provider's header, never to the plain fake model.
    let mut key_problems = tlsfront::scan_for_keys(
        &lines,
        Some(&test_fs),
        &[key_a.as_str(), key_d.as_str(), fakemodel::LEAK_MARKER],
    );
    let marked = model.as_ref().map_or(0, |m| m.marked())
        + front.as_ref().map_or(0, |f| f.marked())
        + front2.as_ref().map_or(0, |f| f.marked());
    if marked > 0 {
        key_problems.push(format!(
            "{marked} request(s) to a model carried input typed after a key prompt"
        ));
    }
    if let Some(f) = &front2
        && !f.auth_seen().is_empty()
    {
        key_problems.push(format!(
            "the front certified only by a user CA received {} credential(s)",
            f.auth_seen().len()
        ));
    }
    if let Some(m) = &model
        && !m.auth_seen().is_empty()
    {
        key_problems.push(format!(
            "the plain fake model received {} credential header(s)",
            m.auth_seen().len()
        ));
    }
    if let Some(f) = &front {
        if let Err(e) = tlsfront::check_auth(&f.auth_seen(), &key_a, &key_d) {
            key_problems.push(e);
        }
        let filtered = o.append.contains("utest=");
        if verdict == Some(true) && !o.no_rng && !filtered && f.auth_seen().is_empty() {
            key_problems.push("the direct path never reached the TLS front".into());
        }
        eprintln!(
            "xtask: TLS front: {} request(s), {} with a key",
            f.requests(),
            f.auth_seen().len()
        );
    }
    if !key_problems.is_empty() {
        for p in &key_problems {
            eprintln!("xtask: KEY CHECK FAILED: {p}");
        }
        verdict = Some(false);
    }
    let console_problems = consolecheck::problems(&lines, !o.append.contains("utest="));
    if !console_problems.is_empty() {
        for p in &console_problems {
            eprintln!("xtask: CONSOLE CHECK FAILED: {p}");
        }
        verdict = Some(false);
    }
    // (A filter on the command line may leave out the test that writes the mark.)
    if verdict == Some(true)
        && !o.append.contains("test=")
        && let Err(e) = disk::check_pc_disks(&cfg.pc_disks)
    {
        eprintln!("xtask: DISK CHECK FAILED: {e}");
        verdict = Some(false);
    }
    // Whatever the verdict and the filter.
    if let Err(e) = disk::check_other_disks(&dir) {
        eprintln!("xtask: DISK CHECK FAILED: {e}");
        verdict = Some(false);
    }
    match verdict {
        Some(true) => {
            eprintln!("xtask: {arch_name} tests PASSED in {secs:.2}s");
            Ok(true)
        }
        Some(false) => {
            eprintln!("xtask: {arch_name} tests FAILED after {secs:.2}s");
            Ok(false)
        }
        None if Instant::now() >= deadline => {
            eprintln!(
                "xtask: {arch_name} TIMEOUT after {}s without a verdict",
                timeout.as_secs()
            );
            Ok(false)
        }
        None => {
            eprintln!("xtask: {arch_name}: QEMU exited without a verdict after {secs:.2}s");
            Ok(false)
        }
    }
}

/// A real key goes only into the disk `run` boots with the production image: never with the
/// test configuration (`test`, `e2e`, `fstest`, `--selftest`), whose image trusts the
/// throw-away test CA (its private key is under target/tls-test/) and gives `/bin/tests` the
/// store's right.
fn agent_key_allowed(args: &[String]) -> Result<(), String> {
    let wants = args
        .iter()
        .any(|a| a == "--agent-key" || a == "--agent-origin");
    if !wants {
        return Ok(());
    }
    if args.first().map(String::as_str) != Some("run") {
        return Err(
            "--agent-key/--agent-origin are for `run` only (test boots use fake keys)".into(),
        );
    }
    if args.iter().any(|a| a == "--selftest") {
        return Err(
            "--agent-key is refused with --selftest: the test image trusts the throw-away test CA \
             and lets /bin/tests read the secret store"
                .into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Arch {
    Aarch64,
    X86_64,
    All,
}

/// Removes `--arch X` from the options.
pub(crate) fn take_arch(args: &[String]) -> Result<(Arch, Vec<String>), String> {
    let mut arch = Arch::All;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--arch" {
            arch = match it.next().map(String::as_str) {
                Some("aarch64" | "arm64") => Arch::Aarch64,
                Some("x86_64" | "x64") => Arch::X86_64,
                Some("all") => Arch::All,
                other => {
                    return Err(format!(
                        "--arch wants aarch64, x86_64 or all, not {other:?}"
                    ));
                }
            };
        } else {
            rest.push(a.clone());
        }
    }
    Ok((arch, rest))
}

/// Removes `--icount on|off` from the options (`test` only: the other commands refuse it).
fn take_icount(args: &[String]) -> Result<(Option<bool>, Vec<String>), String> {
    let mut icount = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--icount" => {
                icount = match it.next().map(String::as_str) {
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    other => return Err(format!("--icount wants on or off, not {other:?}")),
                }
            }
            // What follows is QEMU's.
            "--" => {
                rest.push(a.clone());
                rest.extend(it.by_ref().cloned());
            }
            _ => rest.push(a.clone()),
        }
    }
    Ok((icount, rest))
}

/// Whether the suite's guest counts instructions for its clock (QEMU's `-icount`), so that what
/// it measures is its own work and not the pauses of this computer. That needs software
/// emulation, and one CPU: with more, they would take turns on one host thread. Not on x86_64
/// (KVM where there is one, and not tried with software emulation).
fn use_icount(asked: Option<bool>, x86: bool, accel: Accel, smp: u32) -> Result<bool, String> {
    let can = !x86 && accel == Accel::Tcg && smp == 1;
    if asked == Some(true) && !can {
        return Err("--icount on: only for aarch64 with software emulation and one CPU".into());
    }
    Ok(asked.unwrap_or(true) && can)
}

/// The parity rule (plan v5): a change counts only when the gates pass on every architecture.
/// The x86_64 boot gates are quick, so they go first; then the test suite on each.
fn test_arches(o: &Opts, arch: Arch) -> Result<ExitCode, String> {
    if arch != Arch::Aarch64 {
        let mut x = Vec::new();
        if !o.release {
            x.push("--debug".to_string());
        }
        if o.tcg {
            x.push("--tcg".to_string());
        }
        if !bootx86::run(&x)? || !bootx86::run_generic(&x)? || !test(o, Arch::X86_64)? {
            return Ok(ExitCode::FAILURE);
        }
    }
    if arch != Arch::X86_64 && !test(o, Arch::Aarch64)? {
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        eprint!("{USAGE}");
        return ExitCode::FAILURE;
    };
    if matches!(cmd.as_str(), "test" | "e2e" | "fstest") {
        SELFTEST.store(true, Ordering::Relaxed);
    }
    if let Err(e) = agent_key_allowed(&args) {
        eprintln!("xtask: {e}");
        return ExitCode::FAILURE;
    }
    // Commands with their own positional arguments (they use `parse` for the common options).
    let own = match cmd.as_str() {
        "screenshot" => Some(screenshot::main(&args[1..])),
        "e2e" => Some(e2e::main(&args[1..])),
        "fstest" => Some(fstest::main(&args[1..])),
        "disk" => Some(disk::main(&args[1..])),
        "image" => Some(image_cmd(&args[1..])),
        "relay" => Some(relay::main(&args[1..])),
        "firmware" => Some(firmware::main(&args[1..])),
        "boot-x86" => Some(bootx86::main(&args[1..])),
        _ => None,
    };
    if let Some(r) = own {
        return r.unwrap_or_else(|e| {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        });
    }
    // `--arch aarch64|x86_64|all`: which architectures' gates `test` runs. The other commands
    // take one architecture, with the common options.
    let (arch, icount, rest) = if cmd != "test" {
        (Arch::All, None, args[1..].to_vec())
    } else {
        let taken = take_icount(&args[1..])
            .and_then(|(icount, rest)| take_arch(&rest).map(|(arch, rest)| (arch, icount, rest)));
        match taken {
            Ok(v) => v,
            Err(e) => {
                eprintln!("xtask: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let opts = match parse(&rest) {
        Ok(o) => Opts { icount, ..o },
        Err(e) => {
            eprintln!("xtask: {e}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let r = match cmd.as_str() {
        "build" if opts.x86 => bootx86::Suite::build(opts.release).map(|_| ExitCode::SUCCESS),
        "build" => build(&opts).map(|_| ExitCode::SUCCESS),
        "run" => run(&opts),
        "test" => test_arches(&opts, arch),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    };
    match r {
        Ok(c) => c,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Accel, agent_key_allowed, take_icount, use_icount};

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn icount_only_where_it_works() {
        let on = |x86, accel, smp| use_icount(None, x86, accel, smp);
        assert_eq!(on(false, Accel::Tcg, 1), Ok(true));
        for (x86, accel, smp) in [
            (false, Accel::Tcg, 2),
            (false, Accel::Hvf, 1),
            (false, Accel::Kvm, 1),
            (true, Accel::Tcg, 1),
            (true, Accel::Kvm, 1),
        ] {
            assert_eq!(on(x86, accel, smp), Ok(false));
            assert!(use_icount(Some(true), x86, accel, smp).is_err());
            assert_eq!(use_icount(Some(false), x86, accel, smp), Ok(false));
        }
        assert_eq!(use_icount(Some(true), false, Accel::Tcg, 1), Ok(true));
        assert_eq!(use_icount(Some(false), false, Accel::Tcg, 1), Ok(false));
    }

    #[test]
    fn icount_option_is_taken_out() {
        let (v, rest) = take_icount(&args("--release --icount off --smp 1")).unwrap();
        assert_eq!((v, rest), (Some(false), args("--release --smp 1")));
        // After `--` the arguments are QEMU's.
        let (v, rest) = take_icount(&args("--icount on -- --icount x")).unwrap();
        assert_eq!((v, rest), (Some(true), args("-- --icount x")));
        assert!(take_icount(&args("--icount")).is_err());
        assert!(take_icount(&args("--icount 1")).is_err());
        assert_eq!(take_icount(&args("--tcg")).unwrap().0, None);
    }

    #[test]
    fn agent_key_only_for_a_production_run() {
        assert!(agent_key_allowed(&args("run --agent-key anthropic")).is_ok());
        assert!(
            agent_key_allowed(&args(
                "run --release --agent-key deepseek --agent-origin https://h"
            ))
            .is_ok()
        );
        assert!(agent_key_allowed(&args("run --selftest")).is_ok());
        assert!(agent_key_allowed(&args("test")).is_ok());
        for bad in [
            "run --selftest --agent-key anthropic",
            "run --agent-key anthropic --selftest",
            "run --agent-origin https://h --selftest",
            "test --agent-key anthropic",
            "e2e --agent-key anthropic",
            "fstest --agent-key anthropic",
            "build --agent-key anthropic",
            "screenshot x.png --agent-key anthropic",
        ] {
            assert!(agent_key_allowed(&args(bad)).is_err(), "{bad}");
        }
    }
}
