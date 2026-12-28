//! `cargo xtask boot-x86`: builds the x86_64 UEFI loader (`BOOTX64.EFI`, crate `sora-efi-x64`),
//! boots it under QEMU + OVMF and checks what it prints on COM1. This is the gate `BOOT x86_64`.
//! `cargo xtask test` also boots the generic kernel (`sora-kernel`) the same way: its
//! self-tests, then as a system, with the system image, up to the shell on the serial line, and
//! last to run the test suite (`Suite`, driven by `test` in `main.rs`, as on aarch64).
//!
//! The ESP is a QEMU `fat:` directory (no image to write yet): `EFI/BOOT/BOOTX64.EFI`, and
//! under `sora` the `kernel`, the `sysimg` and, if any, the `cmdline`.
//!
//! OVMF: `SORA_OVMF_CODE` + `SORA_OVMF_VARS`, else the usual distribution paths, else (with the
//! `ovmf` cargo feature, ADR-049) the `ovmf-prebuilt` crate downloads and caches a pinned build.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::qemu::{Display, Gpu, InputDevices, QemuConfig};

const LOADER_TARGET: &str = "x86_64-unknown-uefi";
const KERNEL_TARGET: &str = "x86_64-unknown-none";
const BANNER: &str = "SORAOS boot (x86_64 UEFI)";

const USAGE: &str = "\
usage: cargo xtask boot-x86 [options]

Builds BOOTX64.EFI and the x86_64 kernel (ELF in \\sora\\kernel), boots it in QEMU (q35 + OVMF) and checks the serial log.

options:
  --run           instead of checking: build the system (kernel and system image) and run it,
                  with a window and the serial shell on this terminal (the disks are new
                  each time)
  --debug         debug profile of the loader (default: release)
  --tcg           force TCG emulation (default: KVM when /dev/kvm is usable)
  --timeout S     seconds to wait for `boot: ok` (default 90)
  --keep          leave the QEMU log in target/boot-x86/serial.log (always written)
";

struct Opts {
    release: bool,
    tcg: bool,
    timeout: u64,
    run: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        release: true,
        tcg: false,
        timeout: 90,
        run: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--debug" => o.release = false,
            "--tcg" => o.tcg = true,
            "--keep" => {}
            "--run" => o.run = true,
            "--timeout" => {
                o.timeout = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--timeout needs a number of seconds")?
            }
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown option '{other}'\n\n{USAGE}")),
        }
    }
    Ok(o)
}

/// Builds `package` for `target` and returns the produced file (`<bin>` + `ext`).
fn build(
    package: &str,
    target: &str,
    release: bool,
    extra: &[&str],
    ext: &str,
    env: Option<(&str, &Path)>,
) -> Result<PathBuf, String> {
    let root = crate::root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut c = Command::new(cargo);
    c.current_dir(&root)
        .args(["build", "-p", package, "--bin", package, "--target", target])
        .args(extra);
    if release {
        c.arg("--release");
    }
    if let Some((name, value)) = env {
        c.env(name, value);
    }
    let st = c.status().map_err(|e| format!("cargo: {e}"))?;
    if !st.success() {
        return Err(format!(
            "build of {package} failed (is the target installed? `rustup target add {target}`)"
        ));
    }
    let p = root
        .join("target")
        .join(target)
        .join(if release { "release" } else { "debug" })
        .join(format!("{package}{ext}"));
    if p.exists() {
        Ok(p)
    } else {
        Err(format!("{} was not produced", p.display()))
    }
}

/// OVMF code and variable-store template.
fn firmware(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if let (Some(c), Some(v)) = (env("SORA_OVMF_CODE"), env("SORA_OVMF_VARS")) {
        return Ok((c, v));
    }
    const PAIRS: [(&str, &str); 6] = [
        (
            "/usr/share/OVMF/OVMF_CODE_4M.fd",
            "/usr/share/OVMF/OVMF_VARS_4M.fd",
        ),
        (
            "/usr/share/OVMF/OVMF_CODE.fd",
            "/usr/share/OVMF/OVMF_VARS.fd",
        ),
        (
            "/usr/share/edk2/ovmf/OVMF_CODE.fd",
            "/usr/share/edk2/ovmf/OVMF_VARS.fd",
        ),
        (
            "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
            "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
        ),
        (
            "/usr/share/qemu/edk2-x86_64-code.fd",
            "/usr/share/qemu/edk2-i386-vars.fd",
        ),
        (
            "/opt/homebrew/share/qemu/edk2-x86_64-code.fd",
            "/opt/homebrew/share/qemu/edk2-i386-vars.fd",
        ),
    ];
    for (c, v) in PAIRS {
        if Path::new(c).exists() && Path::new(v).exists() {
            return Ok((c.into(), v.into()));
        }
    }
    prebuilt(root)
}

#[cfg(feature = "ovmf")]
fn prebuilt(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    use ovmf_prebuilt::{Arch, FileType, Prebuilt, Source};
    let p = Prebuilt::fetch(Source::EDK2_STABLE202611_R1, root.join("target/ovmf"))
        .map_err(|e| format!("ovmf-prebuilt: {e}"))?;
    Ok((
        p.get_file(Arch::X64, FileType::Code),
        p.get_file(Arch::X64, FileType::Vars),
    ))
}

#[cfg(not(feature = "ovmf"))]
fn prebuilt(_: &Path) -> Result<(PathBuf, PathBuf), String> {
    Err(
        "no OVMF found: install it (Ubuntu: `sudo apt install ovmf`), set SORA_OVMF_CODE and \
         SORA_OVMF_VARS, or build xtask with `--features ovmf` to download a pinned one"
            .into(),
    )
}

/// Strips terminal escape sequences (OVMF colours its console) and carriage returns.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => {
                if it.peek() == Some(&'[') {
                    it.next();
                    for d in it.by_ref() {
                        if d.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            }
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Checks the serial log of a boot; returns the lines worth showing.
pub fn check_log(log: &str) -> Result<Vec<String>, String> {
    let log = clean(log);
    let line = |prefix: &str| log.lines().find(|l| l.trim_start().starts_with(prefix));
    let mut shown = Vec::new();
    if !log.contains(BANNER) {
        return Err(format!("banner {BANNER:?} not seen"));
    }
    shown.push(BANNER.to_string());
    let mem = line("memory:").ok_or("no `memory:` line")?;
    let usable_mib: u64 = mem
        .split(" MiB usable")
        .next()
        .and_then(|h| h.rsplit(' ').next())
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("cannot read the usable memory from {mem:?}"))?;
    if usable_mib == 0 {
        return Err(format!("no usable memory: {mem:?}"));
    }
    shown.push(mem.trim().to_string());
    let acpi = line("acpi:").ok_or("no `acpi:` line")?;
    if !acpi.contains("revision") {
        return Err(format!("no valid ACPI RSDP: {acpi:?}"));
    }
    shown.push(acpi.trim().to_string());
    if let Some(g) = line("gop:") {
        shown.push(g.trim().to_string());
    }
    if line("boot: FAILED").is_some() {
        return Err("the loader reported a failure".into());
    }
    if line("boot: ok").is_none() {
        return Err("`boot: ok` (after ExitBootServices) not seen".into());
    }
    shown.push("boot: ok".into());
    // The kernel's own lines (after the loader's `boot: ok`).
    let after = log
        .split_once("boot: ok")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let kline = |prefix: &str| after.lines().find(|l| l.trim_start().starts_with(prefix));
    let bi = kline("kernel: bootinfo").ok_or("the kernel printed no `kernel: bootinfo` line")?;
    let kernel_mib: u64 = bi
        .split(" MiB usable")
        .next()
        .and_then(|h| h.rsplit(' ').next())
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("cannot read the usable memory from {bi:?}"))?;
    // The kernel reads the same map minus its own image and the BootInfo block.
    if kernel_mib == 0 || kernel_mib > usable_mib {
        return Err(format!(
            "kernel and loader disagree on memory: {bi:?} vs {mem:?}"
        ));
    }
    shown.push(bi.trim().to_string());
    let pl = kline("kernel: platform:").ok_or("the kernel printed no `kernel: platform:` line")?;
    let ram_mib: u64 = pl
        .split(" MiB ram")
        .next()
        .and_then(|h| h.rsplit(' ').next())
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("cannot read the RAM size from {pl:?}"))?;
    // Platform RAM = usable + ACPI tables + kernel + BootInfo: never less than the usable part.
    if ram_mib < kernel_mib {
        return Err(format!(
            "Platform has less RAM than BootInfo has usable: {pl:?}"
        ));
    }
    shown.push(pl.trim().to_string());
    if kline("kernel: gdt+idt+tss loaded").is_none() {
        return Err("the kernel did not load its GDT, IDT and TSS".into());
    }
    if kline("kernel: paging on").is_none() {
        return Err("the kernel did not switch to its own page tables".into());
    }
    // W^X and NX must really be enforced: each forbidden access has to fault, with the right
    // error code (the kernel checks the code and CR2 itself).
    for t in [
        "write .text",
        "write .rodata",
        "exec .data",
        "exec stack",
        "read null page",
        "write null page",
    ] {
        let want = format!("kernel: paging test {t}: ok");
        if kline(&want).is_none() {
            return Err(format!("paging test `{t}` did not pass"));
        }
    }
    if kline("kernel: framebuffer").is_some()
        && kline("kernel: paging test framebuffer: ok").is_none()
    {
        return Err("the framebuffer mapping did not work".into());
    }
    if kline("kernel: paging ok").is_none() {
        return Err("`kernel: paging ok` not seen".into());
    }
    shown.push("kernel: paging ok (W^X, NX, null page unmapped)".into());
    // The frame allocator checked itself against the loader's map; require its verdict and a
    // sane amount of memory.
    let Some(fl) = kline("kernel: frames:") else {
        return Err("`kernel: frames:` not seen".into());
    };
    if !fl.contains("allocator test ok") {
        return Err(format!("frame allocator test did not pass: {fl}"));
    }
    shown.push(fl.trim().to_string());
    // The machine as ACPI describes it: every CPU we gave QEMU, an I/O APIC and the PCI ECAM.
    let Some(al) = kline("kernel: acpi:") else {
        return Err("`kernel: acpi:` not seen".into());
    };
    if !al.contains(&format!("; {SMP} cpus")) {
        return Err(format!("ACPI did not list {SMP} CPUs: {al}"));
    }
    if !al.contains("1 ioapic(s)") || !al.contains("1 ecam window(s)") || al.contains("FAILED") {
        return Err(format!(
            "ACPI is missing the I/O APIC or the PCI ECAM: {al}"
        ));
    }
    shown.push(al.trim().to_string());
    // Interrupt controllers quiet, then a timer that ticks at the requested rate.
    let Some(pl) = kline("kernel: apic:") else {
        return Err("`kernel: apic:` not seen".into());
    };
    if !(pl.contains("xapic") || pl.contains("x2apic"))
        || !pl.contains("inputs masked")
        || !pl.contains("8259 pic masked")
        || pl.contains("FAILED")
    {
        return Err(format!(
            "the interrupt controllers did not come up quiet: {pl}"
        ));
    }
    shown.push(pl.trim().to_string());
    let Some(cl) = kline("kernel: timer: tsc") else {
        return Err("`kernel: timer: tsc` (calibration) not seen".into());
    };
    if !(cl.contains("mode tsc-deadline") || cl.contains("mode one-shot")) {
        return Err(format!("timer mode unknown: {cl}"));
    }
    shown.push(cl.trim().to_string());
    let Some(tl) = kline("kernel: timer: 20 ticks") else {
        return Err("the timer self-test did not finish (no `kernel: timer: 20 ticks`)".into());
    };
    if !tl.trim_end().ends_with(": ok") {
        return Err(format!("timer self-test failed: {tl}"));
    }
    shown.push(tl.trim().to_string());
    // The other CPUs: each one online, its own timer, IPIs both ways, then the total.
    for cpu in 1..SMP {
        let online = format!("kernel: smp: cpu {cpu} online");
        let Some(l) = kline(&online) else {
            return Err(format!("cpu {cpu} did not come online (no `{online}`)"));
        };
        shown.push(l.trim().to_string());
        let Some(t) = kline(&format!("kernel: smp: cpu {cpu} timer:")) else {
            return Err(format!("cpu {cpu}: its timer self-test did not finish"));
        };
        if !t.trim_end().ends_with(": ok") {
            return Err(format!("cpu {cpu}: timer self-test failed: {t}"));
        }
        shown.push(t.trim().to_string());
        let Some(p) = kline(&format!("kernel: smp: ping-pong with cpu {cpu}:")) else {
            return Err(format!("cpu {cpu}: the IPI ping-pong did not finish"));
        };
        if !p.contains("100 round trips") || !p.trim_end().ends_with(": ok") {
            return Err(format!("cpu {cpu}: ping-pong failed: {p}"));
        }
        shown.push(p.trim().to_string());
    }
    let total = format!("kernel: smp: {SMP} cpus online");
    if kline(&total).is_none() {
        return Err(format!("`{total}` not seen"));
    }
    shown.push(total);
    // Ring 3: the syscall path, then four faults the user task must not get away with.
    let Some(ul) = kline("kernel: user: syscall on") else {
        return Err("`kernel: user: syscall on` not seen".into());
    };
    shown.push(ul.trim().to_string());
    if kline("user: hello from ring 3").is_none() {
        return Err("the user task's `write` did not reach the console".into());
    }
    let Some(ut) = kline("kernel: user: syscall test ok") else {
        return Err("the user syscall test did not pass".into());
    };
    shown.push(ut.trim().to_string());
    for (name, pf) in [
        ("kernel read", "#PF error 0x5, cr2 0x200000"),
        ("cli", "#GP error 0x0"),
        ("code write", "#PF error 0x7"),
        ("stack exec", "#PF error 0x15"),
    ] {
        let want = format!("kernel: user: fault test {name} ok");
        let Some(l) = kline(&want) else {
            return Err(format!("user fault test `{name}` did not pass"));
        };
        if !l.contains(pf) {
            return Err(format!("user fault test `{name}`: unexpected fault: {l}"));
        }
    }
    if kline("kernel: user: ok").is_none() {
        return Err("`kernel: user: ok` not seen".into());
    }
    shown.push("kernel: user: ok (syscall/sysret; ring 3 faults: kernel read, cli, code write, stack exec)".into());
    // Every exception the kernel provokes on purpose must have been taken and handled.
    for t in ["#BP", "#UD", "#DE", "#GP", "#PF", "#DF"] {
        let want = format!("kernel: exception test {t}: ok");
        if kline(&want).is_none() {
            return Err(format!("exception test {t} did not pass"));
        }
    }
    if kline("kernel: exceptions ok").is_none() {
        return Err("`kernel: exceptions ok` not seen".into());
    }
    shown.push("kernel: exceptions ok (#BP #UD #DE #GP #PF #DF on IST)".into());
    if kline("kernel: ok").is_none() {
        return Err("`kernel: ok` not seen (the kernel did not start or rejected BootInfo)".into());
    }
    shown.push("kernel: ok".into());
    Ok(shown)
}

/// RAM of the boot gates, as `cargo xtask run`: the kernel tests commit VMOs of up to 256 MiB.
const MEM_MB: u32 = 512;

/// CPUs QEMU gives the guest; the kernel must find all of them in the MADT.
const SMP: u32 = 2;

/// The x86_64 userspace programs, the probe of the self-test kernel and the system image.
struct System {
    image: PathBuf,
    probe: PathBuf,
}

fn build_system(release: bool) -> Result<System, String> {
    let root = crate::root();
    let programs = crate::userland::programs(&root)?;
    let mut packages: Vec<&str> = programs.iter().map(String::as_str).collect();
    packages.push("fpcheck");
    let mut built = crate::userx86::build(&root, &packages, release)?;
    println!("xtask: {} x86_64 user programs built", programs.len());
    let probe = built.pop().ok_or("no userspace program was built")?;
    let image = crate::userland::build_x86(&root, release, &programs, &built)?;
    Ok(System { image, probe })
}

/// The kernel built with `extra` cargo arguments, copied to `work`: the next build of the
/// package (with other features) writes the same file.
fn build_kernel(release: bool, work: &Path, extra: &[&str]) -> Result<PathBuf, String> {
    let kernel = build("sora-kernel", KERNEL_TARGET, release, extra, "", None)?;
    std::fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
    let copy = work.join("sora-kernel");
    std::fs::copy(&kernel, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
    Ok(copy)
}

/// The `BOOT x86_64 (sora-kernel)` gate: the generic kernel boots through our loader, first
/// with its self-tests (one CPU, then more), then as a system, up to the shell on the serial
/// line, which is typed a command.
pub fn run_generic(args: &[String]) -> Result<bool, String> {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            print!("{e}");
            return Ok(false);
        }
    };
    let root = crate::root();
    let efi = build("sora-efi-x64", LOADER_TARGET, o.release, &[], ".efi", None)?;
    let system = build_system(o.release)?;
    let user_work = root.join("target/boot-x86-user");
    let user_kernel = build_kernel(o.release, &user_work, &[])?;
    let features = ["--features", "user-probe"];
    let kernel = build(
        "sora-kernel",
        KERNEL_TARGET,
        o.release,
        &features,
        "",
        Some(("SORA_USER_PROBE", &system.probe)),
    )?;
    // One CPU runs the kernel's tests; a second boot, with more, checks SMP.
    for cpus in [1, SMP] {
        let work = root.join(format!("target/boot-x86-sora{cpus}"));
        if !check_generic_boot(&o, &efi, &kernel, &work, cpus)? {
            return Ok(false);
        }
    }
    if !check_user_boot(&o, &efi, &user_kernel, &system.image, &user_work)? {
        return Ok(false);
    }
    check_firmware_display_boot(&o, &efi, &user_kernel, &system.image)
}

/// The system on a machine with no virtio display or input, as a plain PC: a standard VGA card,
/// whose UEFI framebuffer (GOP) the loader hands to the kernel, must carry the desktop, and the
/// PS/2 keyboard and mouse must be found, and the USB ones.
fn check_firmware_display_boot(
    o: &Opts,
    efi: &Path,
    kernel: &Path,
    image: &Path,
) -> Result<bool, String> {
    let work = crate::root().join("target/boot-x86-gop");
    let mut devices = test_devices(&work)?;
    for virtio in ["virtio-gpu-pci", "virtio-keyboard-pci", "virtio-tablet-pci"] {
        let at = devices.iter().position(|a| a.starts_with(virtio));
        // With its `-device`.
        let at = at.ok_or_else(|| format!("no {virtio} among the test devices"))?;
        devices.drain(at - 1..=at);
    }
    let vga = devices.iter().position(|a| a == "-vga");
    let vga = vga.ok_or("no -vga among the test devices")?;
    devices[vga + 1] = "std".into();
    let files = Esp {
        efi,
        kernel,
        sysimg: Some(image),
        cmdline: Some(SYSTEM_CMDLINE),
    };
    let steps = [Step {
        expect: DESKTOP_UP,
        send: "",
    }];
    let (log, done, kvm) = boot(o, &files, &work, SMP, &devices, &steps)?;
    let log = clean(&log);
    let line = |want: &str| log.lines().find(|l| l.contains(want));
    let found =
        |driver: &str, what: &str| log.lines().find(|l| l.contains(driver) && l.contains(what));
    let input = found("ps2: input", " keyboard")
        .zip(found("ps2: input", " mouse"))
        .zip(found("usb: input", " keyboard: "))
        .zip(found("usb: input", " mouse: "));
    let shown = line("simplefb: display ").zip(line(DESKTOP_UP));
    match shown.zip(input) {
        Some(((display, desktop), (((keyboard, mouse), usb_keyboard), usb_mouse))) if done => {
            println!("  {}", display.trim());
            println!("  {}", keyboard.trim());
            println!("  {}", mouse.trim());
            println!("  {}", usb_keyboard.trim());
            println!("  {}", usb_mouse.trim());
            let at = desktop.find(DESKTOP_UP).unwrap_or(0);
            println!("  {}", desktop[at..].trim());
            println!(
                "BOOT x86_64 (sora-kernel, firmware display, {SMP} cpu): ok ({})",
                if kvm { "kvm" } else { "tcg" }
            );
            Ok(true)
        }
        _ => {
            eprintln!(
                "BOOT x86_64 (sora-kernel, firmware display): FAILED: no desktop on the UEFI \
                 framebuffer, or no PS/2 and USB keyboard and mouse{}\nserial log: {}",
                if done { "" } else { " (timeout)" },
                work.join("serial.log").display()
            );
            Ok(false)
        }
    }
}

/// What is typed at the shell, and what each line must be answered with. The answers differ
/// from what is typed, so the echo of a command cannot pass for its output.
const SHELL_STEPS: [Step; 3] = [
    // The desktop first: `exit` powers the system off. The shell is up by then, or takes what
    // is typed when it is.
    Step {
        expect: DESKTOP_UP,
        send: "uname -a; echo sora-$((6*7))\r",
    },
    Step {
        expect: "sora-42",
        send: "exit\r",
    },
    Step {
        expect: "init: shell exited with 0, powering off",
        send: "",
    },
];

/// What the test suite boots: the loader, the kernel with the `selftest` feature and the
/// system image with `/bin/tests` (`crate::selftest()` is on under `test`).
pub struct Suite {
    efi: PathBuf,
    kernel: PathBuf,
    image: PathBuf,
}

impl Suite {
    pub fn build(release: bool) -> Result<Suite, String> {
        if !has_qemu() {
            return Err(
                "qemu-system-x86_64 not found (Ubuntu: `sudo apt install qemu-system-x86 ovmf`)"
                    .into(),
            );
        }
        let efi = build("sora-efi-x64", LOADER_TARGET, true, &[], ".efi", None)?;
        let system = build_system(release)?;
        let work = Suite::work();
        let features: &[&str] = if crate::selftest() {
            &["--features", "selftest"]
        } else {
            &[]
        };
        let kernel = build_kernel(release, &work, features)?;
        Ok(Suite {
            efi,
            kernel,
            image: system.image,
        })
    }

    fn work() -> PathBuf {
        crate::root().join("target/boot-x86-suite")
    }

    /// The QEMU that boots the suite with what `cfg` asks for (command line, CPUs, memory,
    /// disks, network, entropy, display size), and whether it uses KVM.
    pub fn qemu(&self, cfg: &QemuConfig, tcg: bool) -> Result<(Command, bool), String> {
        // The loader takes no more (`sora_boot::CMDLINE_MAX`).
        if cfg.append.len() > 1024 {
            return Err(format!(
                "the command line is {} bytes; the x86_64 loader takes 1024",
                cfg.append.len()
            ));
        }
        let files = Esp {
            efi: &self.efi,
            kernel: &self.kernel,
            sysimg: Some(&self.image),
            cmdline: Some(&cfg.append),
        };
        let o = Opts {
            release: true,
            tcg,
            timeout: 0,
            run: cfg.display == Display::Window,
        };
        qemu(
            &o,
            &files,
            &Suite::work(),
            cfg.smp,
            cfg.mem_mb,
            &suite_devices(cfg),
        )
    }
}

/// The devices of `cfg`, all virtio-pci.
fn suite_devices(cfg: &QemuConfig) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut device = |d: String| {
        args.push("-device".into());
        args.push(format!("{d},disable-legacy=on"));
    };
    if cfg.gpu == Gpu::Virtio {
        let (w, h) = cfg.screen;
        device(format!("virtio-gpu-pci,xres={w},yres={h}"));
    }
    if cfg.input == InputDevices::Virtio {
        device("virtio-keyboard-pci".into());
        device("virtio-tablet-pci".into());
    }
    if cfg.rng {
        device("virtio-rng-pci".into());
    }
    if cfg.net.is_some() {
        device("virtio-net-pci,netdev=n0,romfile=".into());
    }
    for i in 0..cfg.drives.len() {
        device(format!("virtio-blk-pci,drive=hd{i}"));
    }
    if cfg.input == InputDevices::Usb || cfg.usb_extra {
        args.extend(crate::qemu::usb_input_args());
    }
    // `--gpu fb`: a standard VGA card, whose UEFI framebuffer (GOP) is the display.
    let vga = if cfg.gpu == Gpu::Ramfb { "std" } else { "none" };
    args.extend(["-vga".into(), vga.into()]);
    for (i, d) in cfg.drives.iter().enumerate() {
        let ro = if d.read_only { ",readonly=on" } else { "" };
        args.push("-drive".into());
        args.push(format!(
            "if=none,id=hd{i},format=raw,file={}{ro}",
            d.path.display()
        ));
    }
    args.extend(crate::qemu::pc_disk_args(&cfg.pc_disks));
    if let Some(s) = &cfg.sound {
        args.extend(s.args("virtio-sound-pci"));
    }
    if let Some(forward) = &cfg.net {
        let mut net = String::from("user,id=n0");
        for f in forward {
            net.push_str(",hostfwd=");
            net.push_str(f);
        }
        args.extend(["-netdev".into(), net]);
        if cfg.second_nic {
            args.extend([
                "-netdev".into(),
                "user,id=n1,net=10.0.3.0/24".into(),
                "-device".into(),
                "virtio-net-pci,netdev=n1,romfile=,disable-legacy=on".into(),
            ]);
            args.extend(crate::qemu::usb_net_args());
        }
    }
    args.extend(cfg.extra.iter().cloned());
    args
}

/// The command line of a system boot: the desktop's mode, whatever the size QEMU's window
/// reports to the display device.
const SYSTEM_CMDLINE: &str = "res=1280x800";

const DESKTOP_UP: &str = "compositor: ready, first frame on screen";

/// Added to the log by [`boot`] when QEMU ended by itself.
const POWERED_OFF: &str = "xtask: qemu exited";

fn check_user_boot(
    o: &Opts,
    efi: &Path,
    kernel: &Path,
    image: &Path,
    work: &Path,
) -> Result<bool, String> {
    let devices = test_devices(work)?;
    let files = Esp {
        efi,
        kernel,
        sysimg: Some(image),
        cmdline: Some(SYSTEM_CMDLINE),
    };
    let (log, done, kvm) = boot(o, &files, work, SMP, &devices, &SHELL_STEPS)?;
    let checked = check_user_log(&log).and_then(|lines| {
        // `exit` at the shell ends in ACPI S5: QEMU leaves by itself.
        if log.contains(POWERED_OFF) {
            Ok(lines)
        } else {
            Err("the machine did not power off".into())
        }
    });
    match checked {
        Ok(lines) => {
            for l in lines {
                println!("  {l}");
            }
            println!(
                "BOOT x86_64 (sora-kernel, system, {SMP} cpu): ok ({})",
                if kvm { "kvm" } else { "tcg" }
            );
            Ok(true)
        }
        Err(e) => {
            eprintln!(
                "BOOT x86_64 (sora-kernel, system): FAILED: {e}{}\nserial log: {}",
                if done { "" } else { " (timeout)" },
                work.join("serial.log").display()
            );
            Ok(false)
        }
    }
}

/// Checks the serial log of the boot as a system; returns the lines worth showing.
fn check_user_log(log: &str) -> Result<Vec<String>, String> {
    let log = clean(log);
    let after = log
        .split_once("boot: ok")
        .map(|(_, rest)| rest)
        .ok_or("the loader did not reach `boot: ok`")?;
    let mut lines = after.lines();
    let mut shown = Vec::new();
    // Beside the shell, which it starts in parallel with.
    let desktop = after
        .lines()
        .find(|l| l.contains(DESKTOP_UP))
        .ok_or_else(|| format!("no `{DESKTOP_UP}` line"))?;
    // In this order: each is looked for after the one before.
    for want in [
        "fs: system image at",
        "proc: started /bin/init",
        "init: pid ",
        "SORAOS shell. Type 'help'.",
        "x86_64 QEMU q35",
        "sora-42",
        "init: shell exited with 0, powering off",
    ] {
        let l = lines
            .find(|l| l.contains(want))
            .ok_or_else(|| format!("no `{want}` line"))?;
        shown.push(l.trim().to_string());
    }
    // The command line made it from the ESP to user space.
    for want in [", 2 args,", "compositor: 1280x800,"] {
        if !after.contains(want) {
            return Err(format!("no `{want}`: was `{SYSTEM_CMDLINE}` passed on?"));
        }
    }
    // (The shell's prompt may share its line.)
    let at = desktop.find(DESKTOP_UP).unwrap_or(0);
    shown.push(desktop[at..].trim().to_string());
    Ok(shown)
}

/// `cargo xtask image --arch x86_64`: the release loader, kernel and system image on a disk
/// image (`target/x86_64/soraos.img`) that a UEFI PC or virtual machine boots.
pub fn image(data_mib: u64, check: bool, append: &str) -> Result<(), String> {
    let root = crate::root();
    let efi = build("sora-efi-x64", LOADER_TARGET, true, &[], ".efi", None)?;
    let system = build_system(true)?;
    let work = root.join("target/x86_64");
    let kernel = build_kernel(true, &work, &[])?;
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let cmdline = format!("{SYSTEM_CMDLINE} {append}").trim_end().to_string();
    let files = [
        ("/EFI/BOOT/BOOTX64.EFI", read(&efi)?),
        ("/sora/kernel", read(&kernel)?),
        ("/sora/sysimg", read(&system.image)?),
        ("/sora/cmdline", cmdline.into_bytes()),
    ];
    let out = work.join("soraos.img");
    crate::uefi::write_disk_x86(&out, &files, data_mib)?;
    println!(
        "xtask: x86_64 UEFI disk image {} (data partition {data_mib} MiB)",
        out.display()
    );
    if check {
        crate::uefi::verify_disk_x86(&out, &files)?;
        println!("xtask: image re-read: GPT and every ESP file match");
    }
    Ok(())
}

/// `cargo xtask boot-x86 --run`: the system, for a person to use.
fn run_system(o: &Opts) -> Result<bool, String> {
    let root = crate::root();
    let efi = build("sora-efi-x64", LOADER_TARGET, o.release, &[], ".efi", None)?;
    let system = build_system(o.release)?;
    let work = root.join("target/boot-x86-run");
    let kernel = build_kernel(o.release, &work, &[])?;
    let devices = test_devices(&work)?;
    let files = Esp {
        efi: &efi,
        kernel: &kernel,
        sysimg: Some(&system.image),
        cmdline: Some(SYSTEM_CMDLINE),
    };
    let (mut q, _) = qemu(o, &files, &work, SMP, MEM_MB, &devices)?;
    let st = q.status().map_err(|e| qemu_error(&e))?;
    Ok(st.success())
}

fn check_generic_boot(
    o: &Opts,
    efi: &Path,
    kernel: &Path,
    work: &Path,
    cpus: u32,
) -> Result<bool, String> {
    let mut devices = test_devices(work)?;
    let disks = crate::disk::test_pc_disks(work)?;
    devices.extend(crate::qemu::pc_disk_args(&disks));
    let files = Esp {
        efi,
        kernel,
        sysimg: None,
        cmdline: Some("archtest"),
    };
    let last = [Step {
        expect: GENERIC_LAST,
        send: "",
    }];
    let (log, done, kvm) = boot(o, &files, work, cpus, &devices, &last)?;
    match check_generic_log(&log, cpus).and_then(|lines| {
        crate::disk::check_pc_disks(&disks)?;
        Ok(lines)
    }) {
        Ok(lines) => {
            for l in lines {
                println!("  {l}");
            }
            println!(
                "BOOT x86_64 (sora-kernel, {cpus} cpu): ok ({})",
                if kvm { "kvm" } else { "tcg" }
            );
            Ok(true)
        }
        Err(e) => {
            eprintln!(
                "BOOT x86_64 (sora-kernel, {cpus} cpu): FAILED: {e}{}\nserial log: {}",
                if done { "" } else { " (timeout)" },
                work.join("serial.log").display()
            );
            Ok(false)
        }
    }
}

const GENERIC_LAST: &str = "kernel: sora-kernel: ok";

/// The virtio functions of [`test_devices`]; the kernel must drive every one.
const VIRTIO_FUNCTIONS: u32 = 7;

/// QEMU arguments for the devices the generic kernel is tested with, all virtio-pci (the
/// NVMe, SATA and USB disks are `disk::test_pc_disks`): two disks made anew under `work` (`vdb` read-only, with the
/// pattern the test expects), entropy, network (an isolated user network: DHCP answers, nothing
/// leaves the host), display, keyboard and tablet.
fn test_devices(work: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
    let mut args: Vec<String> = Vec::new();
    let mut device = |d: &str| {
        args.push("-device".into());
        // Modern interface only: the kernel does not speak the legacy one.
        args.push(format!("{d},disable-legacy=on"));
    };
    device("virtio-blk-pci,drive=hd0");
    device("virtio-blk-pci,drive=hd1");
    device("virtio-rng-pci");
    // No option ROM: the firmware has nothing to boot from the network.
    device("virtio-net-pci,netdev=n0,romfile=");
    device("virtio-gpu-pci");
    device("virtio-keyboard-pci");
    device("virtio-tablet-pci");
    // No VGA beside it: the virtio display is the screen, the firmware's included.
    args.extend(["-vga".into(), "none".into()]);
    let rw = work.join("vda.img");
    std::fs::File::create(&rw)
        .and_then(|f| f.set_len(crate::disk::TEST_DISK_MIB << 20))
        .map_err(|e| format!("{}: {e}", rw.display()))?;
    let ro = work.join("vdb.img");
    let data: Vec<u8> = (0..crate::disk::RO_DISK_KIB * 1024)
        .map(crate::disk::ro_pattern)
        .collect();
    std::fs::write(&ro, data).map_err(|e| format!("{}: {e}", ro.display()))?;
    for (id, path, extra) in [("hd0", rw, ""), ("hd1", ro, ",readonly=on")] {
        args.push("-drive".into());
        args.push(format!(
            "if=none,id={id},format=raw,file={}{extra}",
            path.display()
        ));
    }
    args.push("-netdev".into());
    args.push("user,id=n0,restrict=on".into());
    args.extend(crate::qemu::usb_input_args());
    Ok(args)
}

/// The text of a line of the generic kernel's console, after its `[time level cpu] ` header.
fn console_text(line: &str) -> Option<&str> {
    let (header, text) = line.trim_start().strip_prefix('[')?.split_once("] ")?;
    // An info line, from any CPU: threads move.
    let cpu = header.rsplit(' ').next()?.strip_prefix('I')?;
    cpu.parse::<u32>().is_ok().then_some(text)
}

/// Checks the serial log of a boot of the generic kernel; returns the lines worth showing.
fn check_generic_log(log: &str, cpus: u32) -> Result<Vec<String>, String> {
    let log = clean(log);
    let after = log
        .split_once("boot: ok")
        .map(|(_, rest)| rest)
        .ok_or("the loader did not reach `boot: ok`")?;
    let mut shown = Vec::new();
    for want in [
        "kernel: SORAOS (sora-kernel) x86_64, running at 0xffffffff8",
        "kernel: bootinfo",
        "kernel: platform:",
        "kernel: exception test #BP: ok",
        "kernel: exception test #UD: ok",
        "kernel: exception test #PF: ok",
        "kernel: exception test #DF: ok",
        "kernel: paging test: ok",
        "kernel: memory test: ok",
        "kernel: timer test: ok",
        "kernel: irq test: ok",
        if cpus == 1 {
            "kernel: scheduler test: ok"
        } else {
            "kernel: smp test: ok"
        },
        "kernel: ring3 test: ok",
        "kernel: float test: ok",
        &format!("kernel: driver test: ok ({VIRTIO_FUNCTIONS} virtio functions on msi-x"),
        GENERIC_LAST,
    ] {
        let l = after
            .lines()
            .find(|l| console_text(l).is_some_and(|t| t.starts_with(want)))
            .ok_or_else(|| format!("no `{want}` line"))?;
        shown.push(l.trim().to_string());
    }
    Ok(shown)
}

/// The files of the ESP a boot starts from.
struct Esp<'a> {
    efi: &'a Path,
    kernel: &'a Path,
    sysimg: Option<&'a Path>,
    cmdline: Option<&'a str>,
}

/// One thing a boot is watched for on the serial line, and what is then typed.
struct Step {
    expect: &'static str,
    send: &'static str,
}

/// The QEMU that boots `files` from a scratch ESP under `work`, the serial line on its standard
/// streams; and whether it uses KVM.
fn qemu(
    o: &Opts,
    files: &Esp,
    work: &Path,
    cpus: u32,
    mem_mb: u32,
    devices: &[String],
) -> Result<(Command, bool), String> {
    let root = crate::root();
    let (code, vars_tpl) = firmware(&root)?;

    let esp = work.join("esp/EFI/BOOT");
    std::fs::create_dir_all(&esp).map_err(|e| format!("{}: {e}", esp.display()))?;
    std::fs::copy(files.efi, esp.join("BOOTX64.EFI")).map_err(|e| e.to_string())?;
    let kdir = work.join("esp/sora");
    std::fs::create_dir_all(&kdir).map_err(|e| format!("{}: {e}", kdir.display()))?;
    std::fs::copy(files.kernel, kdir.join("kernel")).map_err(|e| e.to_string())?;
    let sysimg = kdir.join("sysimg");
    match files.sysimg {
        Some(image) => {
            std::fs::copy(image, &sysimg).map_err(|e| format!("{}: {e}", image.display()))?;
        }
        // Not one left by an earlier boot.
        None => {
            let _ = std::fs::remove_file(&sysimg);
        }
    }
    let cmdline = kdir.join("cmdline");
    match files.cmdline {
        Some(text) => {
            std::fs::write(&cmdline, text).map_err(|e| format!("{}: {e}", cmdline.display()))?;
        }
        None => {
            let _ = std::fs::remove_file(&cmdline);
        }
    }
    let vars = work.join("vars.fd");
    std::fs::copy(&vars_tpl, &vars).map_err(|e| format!("{}: {e}", vars_tpl.display()))?;

    // `/dev/kvm` can exist without being usable (WSL2 without the kvm group, no nested virt).
    let kvm = !o.tcg
        && std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .is_ok();
    let mut q = Command::new("qemu-system-x86_64");
    // The host's API keys stay in xtask.
    q.env_remove("ANTHROPIC_API_KEY")
        .env_remove("DEEPSEEK_API_KEY");
    q.args([
        "-machine",
        if kvm {
            "q35,accel=kvm"
        } else {
            "q35,accel=tcg"
        },
    ])
    .args(["-cpu", if kvm { "host" } else { "max" }])
    .args([
        "-m",
        &mem_mb.to_string(),
        "-smp",
        &cpus.to_string(),
        "-serial",
        "stdio",
    ])
    .args(["-monitor", "none", "-no-reboot"])
    .arg("-drive")
    .arg(format!(
        "if=pflash,format=raw,unit=0,readonly=on,file={}",
        code.display()
    ))
    .arg("-drive")
    .arg(format!(
        "if=pflash,format=raw,unit=1,file={}",
        vars.display()
    ))
    .arg("-drive")
    .arg(format!(
        "format=raw,file=fat:rw:{}",
        work.join("esp").display()
    ))
    .args(devices);
    if !o.run {
        q.args(["-display", "none"]);
    }
    Ok((q, kvm))
}

fn qemu_error(e: &std::io::Error) -> String {
    format!("qemu-system-x86_64: {e} (Ubuntu: `sudo apt install qemu-system-x86`)")
}

/// Boots `files` until every step has been seen (typing what each one asks for), a failure
/// shows, or the timeout. Returns the log, whether it ended by itself and whether KVM was used.
fn boot(
    o: &Opts,
    files: &Esp,
    work: &Path,
    cpus: u32,
    devices: &[String],
    steps: &[Step],
) -> Result<(String, bool, bool), String> {
    let (mut q, kvm) = qemu(o, files, work, cpus, MEM_MB, devices)?;
    q.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = q.spawn().map_err(|e| qemu_error(&e))?;
    let mut input = child.stdin.take().ok_or("no QEMU stdin")?;
    let out = child.stdout.take().ok_or("no QEMU stdout")?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for l in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            if tx.send(String::from_utf8_lossy(&l).into_owned()).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(o.timeout);
    let mut log = String::new();
    let mut done = false;
    let mut steps = steps.iter();
    let mut step = steps.next();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(l) => {
                log.push_str(&l);
                log.push('\n');
                let c = clean(&l);
                if let Some(s) = step
                    && c.contains(s.expect)
                {
                    // A QEMU that is gone shows in the log, not here.
                    let _ = input.write_all(s.send.as_bytes());
                    let _ = input.flush();
                    step = steps.next();
                }
                if step.is_none()
                    || c.contains("boot: FAILED")
                    || c.contains("kernel: bad")
                    || c.contains("kernel: memory map")
                    || c.contains("kernel: panic")
                    || c.contains("kernel: EXCEPTION")
                    || c.contains("FAILED")
                {
                    done = true;
                    break;
                }
            }
            Err(_) => break,
        }
    }
    // A guest that was told to power off gets a while to do it.
    if step.is_none() {
        let grace = Instant::now() + Duration::from_secs(if o.run { 0 } else { 10 });
        while log.contains("powering off") && Instant::now() < grace {
            if child.try_wait().is_ok_and(|s| s.is_some()) {
                log.push_str(POWERED_OFF);
                log.push('\n');
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::write(work.join("serial.log"), &log);
    Ok((log, done, kvm))
}

pub fn main(args: &[String]) -> Result<ExitCode, String> {
    Ok(if run(args)? {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Builds, boots and checks; `Ok(false)` when the boot did not pass (the reason is printed).
pub fn run(args: &[String]) -> Result<bool, String> {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            print!("{e}");
            return Ok(false);
        }
    };
    if !has_qemu() {
        return Err(
            "qemu-system-x86_64 not found (Ubuntu: `sudo apt install qemu-system-x86 ovmf`); \
             `cargo xtask test --arch aarch64` skips the x86_64 gate"
                .into(),
        );
    }
    if o.run {
        return run_system(&o);
    }
    let root = crate::root();
    let efi = build("sora-efi-x64", LOADER_TARGET, o.release, &[], ".efi", None)?;
    let kernel = build("sora-kernel-x64", KERNEL_TARGET, o.release, &[], "", None)?;
    let work = root.join("target/boot-x86");
    let files = Esp {
        efi: &efi,
        kernel: &kernel,
        sysimg: None,
        cmdline: None,
    };
    let last = [Step {
        expect: "kernel: ok",
        send: "",
    }];
    let (log, done, kvm) = boot(&o, &files, &work, SMP, &[], &last)?;

    match check_log(&log) {
        Ok(lines) => {
            for l in lines {
                println!("  {l}");
            }
            println!("BOOT x86_64: ok ({})", if kvm { "kvm" } else { "tcg" });
            Ok(true)
        }
        Err(e) => {
            eprintln!(
                "BOOT x86_64: FAILED: {e}{}\nserial log: {}",
                if done { "" } else { " (timeout)" },
                work.join("serial.log").display()
            );
            Ok(false)
        }
    }
}

fn has_qemu() -> bool {
    Command::new("qemu-system-x86_64")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "\x1b[2JBdsDxe: starting\r\nSORAOS boot (x86_64 UEFI)\r\n\
gop: 1280x800 stride 1280 px format 1 base 0xc0000000 size 4000 KiB\r\n\
acpi: rsdp at 0x7fb7014, revision 2, rsdt 0x7fb2000, xsdt 0x7fb2090\r\n\
memory: 61 descriptors, 241 MiB usable, 12 MiB reserved, 4 MiB mmio, ram top 0x10000000\r\n\
boot: ok\r\n\
kernel: SORAOS x86_64, entered at 0x1000000\r\n\
kernel: bootinfo v1: 20 regions, 240 MiB usable, rsdp 0x7fb7014\r\n\
kernel: platform: 3 ram ranges, 249 MiB ram, 5 reserved ranges, rsdp 0x7fb7014\r\n\
kernel: gdt+idt+tss loaded (cs 0x8, tr 0x18)\r\n\
kernel: paging on: cr3 0x300000, 9 of 64 tables, nx+wp, text r-x rodata r-- data rw-nx\r\n\
kernel: paging test write .text: ok (error 0x3)\r\n\
kernel: paging test write .rodata: ok (error 0x3)\r\n\
kernel: paging test exec .data: ok (error 0x11)\r\n\
kernel: paging test exec stack: ok (error 0x11)\r\n\
kernel: paging test read null page: ok (error 0x0)\r\n\
kernel: paging test write null page: ok (error 0x2)\r\n\
kernel: paging ok: write .text/.rodata, exec .data/stack and the null page all fault\r\n\
kernel: frames: 63000 frames free (246 MiB), 0 MiB of RAM above the tracked range, allocator test ok\r\n\
kernel: acpi: rev 2, 8 tables; 2 cpus (boot apic id 0), lapic 0xfee00000, 1 ioapic(s) (first 0xfec00000), 5 irq overrides, 1 ecam window(s), 0 ignored\r\n\
kernel: apic: xapic (mmio) at 0xfee00000, id 0; i/o apic at 0xfec00000: version 0x20, 24 inputs masked; 8259 pic masked\r\n\
kernel: timer: tsc 1000 MHz, lapic counter 62500 kHz, mode one-shot\r\n\
kernel: timer: 20 ticks of 10000 us: min 10003 us, mean 10020 us: ok\r\n\
kernel: smp: cpu 1 online (apic id 1, local apic id 1)\r\n\
kernel: smp: cpu 1 timer: 5 ticks of 10000 us: min 10010 us, mean 10050 us: ok\r\n\
kernel: smp: ping-pong with cpu 1: 100 round trips, mean 12 us: ok\r\n\
kernel: smp: 2 cpus online\r\n\
kernel: user: syscall on; smep on, smap on; task pages at 0x7f0000000000 (code r-x) and 0x7f0000100000 (stack rw- NX)\r\n\
user: hello from ring 3\r\n\
kernel: user: syscall test ok (write, add, getcpu, unknown number, bad pointer)\r\n\
kernel: user: fault test kernel read ok (#PF error 0x5, cr2 0x200000)\r\n\
kernel: user: fault test cli ok (#GP error 0x0)\r\n\
kernel: user: fault test code write ok (#PF error 0x7, cr2 0x7f000000fd0)\r\n\
kernel: user: fault test stack exec ok (#PF error 0x15, cr2 0x7f0000101ff0)\r\n\
kernel: user: ok\r\n\
kernel: exception test #BP: ok (error 0x0)\r\n\
kernel: exception test #UD: ok (error 0x0)\r\n\
kernel: exception test #DE: ok (error 0x0)\r\n\
kernel: exception test #GP: ok (error 0x0)\r\n\
kernel: exception test #PF: ok (error 0x0)\r\n\
kernel: exception test #DF: ok (on its own IST stack)\r\n\
kernel: exceptions ok: #BP #UD #DE #GP #PF #DF\r\n\
kernel: ok\r\n";

    const SYSTEM: &str = "boot: ok\r\n\
[   0.19 I0] fs: system image at 0x1af04000, 16804 KiB, 56 entries\r\n\
[   0.21 I0] proc: started /bin/init (pid 7)\r\n\
init: pid 7, 2 args, console yes, display yes, input yes\r\n\
\x1b[1mSORAOS shell. Type 'help'.\r\n\
sora:/data$ compositor: 1280x800, 9 apps\r\n\
compositor: ready, first frame on screen at 572 ms uptime (300 ms after start)\r\n\
sora:/data$ uname -a; echo sora-$((6*7))\r\n\
SORAOS 0.1.0 x86_64 QEMU q35 (2 CPUs)\r\n\
sora-42\r\n\
sora:/data$ exit\r\n\
init: shell exited with 0, powering off\r\n";

    #[test]
    fn a_system_log_passes_only_with_every_line_in_its_place() {
        let shown = check_user_log(SYSTEM).unwrap();
        assert_eq!(shown.len(), 8);
        assert!(shown[7].starts_with("compositor: ready"));
        for missing in [
            "fs: system image at",
            "init: pid ",
            "compositor: ready",
            "compositor: 1280x800,",
            ", 2 args,",
            "SORAOS shell",
            "x86_64 QEMU q35",
            "init: shell exited",
        ] {
            assert!(
                check_user_log(&SYSTEM.replace(missing, "-")).is_err(),
                "{missing}"
            );
        }
        // The echo of what is typed is not the shell's answer.
        assert!(check_user_log(&SYSTEM.replace("\nsora-42", "\n-")).is_err());
    }

    #[test]
    fn good_log_passes() {
        let l = check_log(GOOD).unwrap();
        assert_eq!(l.last().unwrap(), "kernel: ok");
        assert!(l.iter().any(|x| x.starts_with("memory: 61")));
    }

    #[test]
    fn bad_logs_fail() {
        assert!(check_log("").unwrap_err().contains("banner"));
        assert!(
            check_log(&GOOD.replace("boot: ok", ""))
                .unwrap_err()
                .contains("boot: ok")
        );
        assert!(
            check_log(&GOOD.replace("241 MiB", "0 MiB"))
                .unwrap_err()
                .contains("no usable")
        );
        assert!(
            check_log(&GOOD.replace("revision 2", "is invalid"))
                .unwrap_err()
                .contains("ACPI")
        );
        assert!(
            check_log(&GOOD.replace("memory:", "mem:"))
                .unwrap_err()
                .contains("memory")
        );
        for (from, to, want) in [
            ("kernel: ok", "", "kernel: ok"),
            ("kernel: gdt+idt+tss loaded", "kernel: x", "GDT"),
            ("kernel: paging on", "kernel: x", "page tables"),
            (
                "kernel: paging test exec .data: ok",
                "kernel: x",
                "exec .data",
            ),
            (
                "kernel: paging test write .text: ok",
                "kernel: x",
                "write .text",
            ),
            ("kernel: paging ok", "kernel: x", "paging ok"),
            ("kernel: frames:", "kernel: x", "frames"),
            ("allocator test ok", "FAILED", "frame allocator"),
            ("2 cpus", "1 cpus", "2 CPUs"),
            ("1 ioapic(s)", "0 ioapic(s)", "I/O APIC"),
            ("kernel: acpi:", "kernel: x", "acpi"),
            ("kernel: apic:", "kernel: x", "apic"),
            ("8259 pic masked", "pic on", "quiet"),
            ("mode one-shot", "mode ?", "timer mode"),
            ("kernel: timer: tsc", "kernel: x", "calibration"),
            ("us: ok", "us: bad", "timer self-test"),
            ("kernel: timer: 20 ticks", "kernel: x", "did not finish"),
            (
                "kernel: smp: cpu 1 online",
                "kernel: x",
                "did not come online",
            ),
            ("kernel: smp: cpu 1 timer:", "kernel: x", "its timer"),
            (
                "100 round trips, mean 12 us: ok",
                "3 round trips",
                "ping-pong failed",
            ),
            ("kernel: smp: 2 cpus online", "kernel: x", "cpus online"),
            ("kernel: user: syscall on", "kernel: x", "syscall on"),
            ("user: hello from ring 3", "user: x", "write"),
            ("kernel: user: syscall test ok", "kernel: x", "syscall test"),
            ("fault test cli ok", "fault test cli bad", "`cli`"),
            ("#PF error 0x15", "#PF error 0x1", "unexpected fault"),
            ("kernel: user: ok", "kernel: x", "user: ok"),
            ("kernel: exception test #PF: ok", "kernel: x", "#PF"),
            ("kernel: exception test #DF: ok", "kernel: x", "#DF"),
            ("kernel: exceptions ok", "kernel: x", "exceptions ok"),
            ("240 MiB", "900 MiB", "disagree"),
            ("kernel: bootinfo", "kernel: x", "bootinfo"),
            ("kernel: platform:", "kernel: p:", "platform"),
            ("249 MiB ram", "100 MiB ram", "less RAM"),
        ] {
            let e = check_log(&GOOD.replace(from, to)).unwrap_err();
            assert!(e.contains(want), "{from:?} -> {e}");
        }
    }

    #[test]
    fn generic_kernel_log() {
        let good = "boot: ok\r\n\
[    0.000000 I0] kernel: SORAOS (sora-kernel) x86_64, running at 0xffffffff80001000\r\n\
[    0.000000 I0] kernel: bootinfo v1: 20 regions, 240 MiB usable\r\n\
[    0.000000 I0] kernel: platform: 3 ram ranges, 249 MiB ram, 5 reserved ranges\r\n\
[    0.000000 I0] kernel: exception test #BP: ok (error 0x0)\r\n\
[    0.000000 I0] kernel: exception test #UD: ok (error 0x0)\r\n\
[    0.000000 I0] kernel: exception test #PF: ok (error 0x0)\r\n\
[    0.000000 I0] kernel: exception test #DF: ok (error 0x0)\r\n\
[    0.000000 I0] kernel: paging test: ok\r\n\
[    0.000000 I0] kernel: memory test: ok\r\n\
[    0.000000 I0] kernel: timer test: ok\r\n\
[    0.000000 I0] kernel: irq test: ok\r\n\
[    0.000000 I0] kernel: scheduler test: ok\r\n\
[    0.000000 I0] kernel: ring3 test: ok\r\n\
[    0.000000 I0] kernel: float test: ok\r\n\
[    0.000000 I0] kernel: driver test: ok (7 virtio functions on msi-x, 9 kernel tests)\r\n\
[    0.000000 I0] kernel: sora-kernel: ok\r\n";
        assert_eq!(check_generic_log(good, 1).unwrap().len(), 16);
        let two = good
            .replace("scheduler test", "smp test")
            .replace("I0] kernel: sora", "I1] kernel: sora");
        assert_eq!(check_generic_log(&two, 2).unwrap().len(), 16);
        assert!(check_generic_log(good, 2).unwrap_err().contains("smp test"));
        for gone in [
            "boot: ok",
            "0xffffffff8",
            "bootinfo",
            "platform:",
            "memory test: ok",
            "irq test: ok",
            "scheduler test: ok",
            "ring3 test: ok",
            "float test: ok",
            "7 virtio functions",
            "sora-kernel: ok",
        ] {
            let e = check_generic_log(&good.replace(gone, "x"), 1);
            assert!(e.is_err(), "passed without {gone:?}");
        }
    }

    #[test]
    fn escapes_are_stripped() {
        assert_eq!(clean("\x1b[1;31mab\x1b[0m\r\n"), "ab\n");
    }
}
