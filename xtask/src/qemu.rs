//! The QEMU command line, in one place. To add devices (virtio-gpu, input, block, ...), extend
//! [`QemuConfig::devices`]; to pass an initramfs set `initrd`; disks go in `drives`.

use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accel {
    Hvf,
    Kvm,
    Tcg,
}

impl Accel {
    /// Best hardware accelerator for this host, TCG otherwise.
    pub fn detect() -> Accel {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            let ok = Command::new("sysctl")
                .args(["-n", "kern.hv_support"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
                .unwrap_or(false);
            if ok {
                return Accel::Hvf;
            }
        }
        if cfg!(all(target_os = "linux", target_arch = "aarch64"))
            && std::path::Path::new("/dev/kvm").exists()
        {
            return Accel::Kvm;
        }
        Accel::Tcg
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    /// Graphical window (cocoa on macOS); serial console still on stdio.
    Window,
    /// No window; serial console on stdio.
    Headless,
}

/// The display device (`--gpu`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gpu {
    /// virtio-gpu-device (the default): the kernel drives it, hardware cursor, any mode.
    Virtio,
    /// QEMU's `ramfb`: a plain framebuffer in guest RAM configured through fw_cfg (the kernel's
    /// `ramfb` driver, or the firmware's GOP under `--uefi`). No hardware cursor.
    Ramfb,
    /// No display device at all (the system boots to the serial shell).
    None,
}

impl Gpu {
    pub fn parse(v: &str) -> Option<Gpu> {
        match v {
            "virtio" => Some(Gpu::Virtio),
            "ramfb" | "fb" => Some(Gpu::Ramfb),
            "none" => Some(Gpu::None),
            _ => None,
        }
    }
}

/// Where keys and pointer motion go (`--input`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputDevices {
    /// virtio keyboard and tablet (the default).
    Virtio,
    /// The machine's own PS/2 keyboard and mouse, with no virtio input device (x86_64).
    Ps2,
    /// A USB keyboard and mouse on an xHCI controller, with no virtio input device.
    Usb,
}

impl InputDevices {
    pub fn parse(v: &str) -> Option<InputDevices> {
        match v {
            "virtio" => Some(InputDevices::Virtio),
            "ps2" => Some(InputDevices::Ps2),
            "usb" => Some(InputDevices::Usb),
            _ => None,
        }
    }
}

/// A CDC Ethernet adapter on a USB controller of its own, on 10.0.4.0/24: the test boot's
/// third network card.
pub fn usb_net_args() -> Vec<String> {
    [
        "-netdev",
        "user,id=n2,net=10.0.4.0/24",
        "-device",
        "qemu-xhci,id=usbnet",
        "-device",
        "usb-net,bus=usbnet.0,netdev=n2",
    ]
    .map(String::from)
    .to_vec()
}

/// An xHCI controller with a keyboard and a mouse on two of its ports.
pub fn usb_input_args() -> Vec<String> {
    [
        "qemu-xhci,id=usb",
        "usb-kbd,bus=usb.0",
        "usb-mouse,bus=usb.0",
    ]
    .iter()
    .flat_map(|d| ["-device".to_string(), d.to_string()])
    .collect()
}

/// Which bus the virtio devices sit on (`--bus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    /// virtio-mmio (`virtio-*-device`), the default.
    Mmio,
    /// virtio-pci (`virtio-*-pci`) on the `virt` PCIe host bridge; the rng sits behind a
    /// PCIe root port so a bridge is always exercised.
    Pci,
    /// Both at once: GPU, tablet and NIC on PCI; keyboard, rng and the disks on MMIO (the
    /// disks stay on one bus so `vda`.. keep their command-line order).
    Mixed,
}

impl Bus {
    pub fn parse(v: &str) -> Option<Bus> {
        match v {
            "mmio" => Some(Bus::Mmio),
            "pci" => Some(Bus::Pci),
            "mixed" => Some(Bus::Mixed),
            _ => None,
        }
    }
}

/// Boot through UEFI firmware from a disk image instead of `-kernel`/`-initrd`.
#[derive(Clone, Debug)]
pub struct UefiBoot {
    /// EDK2 code (read-only pflash 0) and a writable copy of the variable store (pflash 1).
    pub code: PathBuf,
    pub vars: PathBuf,
    /// The GPT disk with the ESP (`cargo xtask image`), attached as the last virtio-blk disk
    /// so `vda`.. keep their meaning, with `bootindex=0` so EDK2 boots it first.
    pub disk: PathBuf,
}

/// A raw disk image attached as a virtio-blk device.
#[derive(Clone, Debug)]
pub struct Drive {
    pub path: PathBuf,
    pub read_only: bool,
}

/// Where `--disk` (and `run`'s default disk) is attached (`--disk-bus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskBus {
    /// virtio-blk (the default).
    Virtio,
    /// An NVMe controller of its own.
    Nvme,
    /// A port of an AHCI controller.
    Sata,
    /// A stick on an xHCI controller.
    Usb,
}

impl DiskBus {
    pub fn parse(v: &str) -> Option<DiskBus> {
        match v {
            "virtio" => Some(DiskBus::Virtio),
            "nvme" => Some(DiskBus::Nvme),
            "sata" => Some(DiskBus::Sata),
            "usb" => Some(DiskBus::Usb),
            _ => None,
        }
    }

    /// The guest's name for the first disk there.
    pub fn first(self) -> &'static str {
        match self {
            DiskBus::Virtio => "vda",
            DiskBus::Nvme => "nvme0n1",
            DiskBus::Sata => "sda",
            DiskBus::Usb => "usb0",
        }
    }
}

/// A raw disk image attached the way a PC has its disks: NVMe, SATA or USB.
#[derive(Clone, Debug)]
pub struct PcDisk {
    pub path: PathBuf,
    pub bus: DiskBus,
    /// Logical block size: 512, or 4096 (NVMe and USB).
    pub block: u32,
    /// A USB stick plugged into a hub, which also gets a second hub with a keyboard.
    pub behind_hub: bool,
    pub serial: String,
    /// QEMU `blkdebug` rules: errors to inject.
    pub faults: Option<PathBuf>,
}

impl PcDisk {
    /// `drive` on `bus`, for the guest's data.
    pub fn data(drive: Drive, bus: DiskBus) -> PcDisk {
        PcDisk {
            path: drive.path,
            bus,
            block: 512,
            behind_hub: false,
            serial: "sora-data".into(),
            faults: None,
        }
    }
}

/// The QEMU arguments of `disks`: `nvme0n1`, `nvme1n1`, ..., `sda`, `sdb`, ... and `usb0`,
/// `usb1`, ... in order. (The SATA ones are on a controller of their own: q35's holds the
/// x86_64 boot disk. So are the USB ones, whether or not the input devices are USB.)
pub fn pc_disk_args(disks: &[PcDisk]) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let mut ports = 0;
    // Root ports of the USB controller taken by sticks, and ports of its hub.
    let (mut usb, mut usb_ports, mut hub_ports) = (false, 0, 0);
    for (i, d) in disks.iter().enumerate() {
        let serial = &d.serial;
        let device = match d.bus {
            DiskBus::Sata => {
                if ports == 0 {
                    a.extend(["-device".into(), "ahci,id=sata".into()]);
                }
                ports += 1;
                format!("ide-hd,bus=sata.{},drive=pc{i},serial={serial}", ports - 1)
            }
            DiskBus::Usb => {
                if !usb {
                    a.extend(["-device".into(), "qemu-xhci,id=usbdisk".into()]);
                    usb = true;
                }
                // Sticks take root ports from the first; the hub the last one (the root
                // disks are found first, so they get the first names).
                let port = if d.behind_hub {
                    if hub_ports == 0 {
                        a.extend(["-device".into(), "usb-hub,bus=usbdisk.0,port=4".into()]);
                        a.extend(["-device".into(), "usb-hub,bus=usbdisk.0,port=4.8".into()]);
                        a.extend(["-device".into(), "usb-kbd,bus=usbdisk.0,port=4.8.1".into()]);
                    }
                    hub_ports += 1;
                    format!("4.{hub_ports}")
                } else {
                    usb_ports += 1;
                    usb_ports.to_string()
                };
                if d.block == 512 {
                    format!("usb-storage,bus=usbdisk.0,port={port},drive=pc{i},serial={serial}")
                } else {
                    // `usb-storage` keeps 512-byte blocks whatever it is told: the bridge
                    // and the SCSI disk of their own do not.
                    a.extend([
                        "-device".into(),
                        format!("usb-bot,id=bot{i},bus=usbdisk.0,port={port},serial={serial}"),
                    ]);
                    format!(
                        "scsi-hd,bus=bot{i}.0,drive=pc{i},logical_block_size={0},\
                         physical_block_size={0}",
                        d.block
                    )
                }
            }
            _ => format!(
                "nvme,serial={serial},drive=pc{i},logical_block_size={0},physical_block_size={0}",
                d.block
            ),
        };
        let faults = match &d.faults {
            Some(rules) => format!("blkdebug:{}:", rules.display()),
            None => String::new(),
        };
        a.extend([
            "-drive".into(),
            format!(
                "if=none,id=pc{i},format=raw,rerror=report,werror=report,file={faults}{}",
                d.path.display()
            ),
            "-device".into(),
            device,
        ]);
    }
    a
}

/// A sound device of the machine (`--sound`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundDevice {
    Virtio,
    /// An Intel HD Audio controller with a codec that has one line out, as in PCs.
    Hda,
}

impl SoundDevice {
    pub fn parse(v: &str) -> Option<SoundDevice> {
        match v {
            "virtio" => Some(SoundDevice::Virtio),
            "hda" => Some(SoundDevice::Hda),
            _ => None,
        }
    }
}

/// A sound device and what of the host plays it: an `-audiodev` without its id, such as `none`,
/// `pa` or `wav,path=FILE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundCard {
    pub device: SoundDevice,
    pub host: String,
}

impl SoundCard {
    /// `virtio`: the name of that device on the machine's bus.
    pub fn args(&self, virtio: &str) -> Vec<String> {
        let mut a = vec!["-audiodev".into(), format!("{},id=snd0", self.host)];
        let mut device = |d: String| a.extend(["-device".into(), d]);
        match self.device {
            SoundDevice::Virtio => device(format!("{virtio},audiodev=snd0")),
            SoundDevice::Hda => {
                device("ich9-intel-hda,id=hda".into());
                device("hda-output,bus=hda.0,audiodev=snd0".into());
            }
        }
        a
    }
}

/// The first of QEMU's sound drivers that should work here; `none` if there is no such.
pub fn host_sound(qemu: &str) -> &'static str {
    let help = Command::new(qemu).args(["-audiodev", "help"]).output();
    let help = help.map_or(String::new(), |o| String::from_utf8_lossy(&o.stdout).into());
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let there = |name: &str| runtime.as_ref().is_some_and(|d| d.join(name).exists());
    let pulse = std::env::var_os("PULSE_SERVER").is_some() || there("pulse/native");
    let known = [
        ("coreaudio", cfg!(target_os = "macos")),
        ("dsound", cfg!(windows)),
        ("pipewire", there("pipewire-0")),
        ("pa", pulse),
        ("alsa", std::path::Path::new("/dev/snd/controlC0").exists()),
    ];
    let works = |d: &&(&str, bool)| d.1 && help.lines().any(|l| l.trim() == d.0);
    known.iter().find(works).map_or("none", |d| d.0)
}

/// Default virtio-gpu scanout size (the kernel uses whatever mode the device reports;
/// `--res WxH` picks another one).
pub const SCREEN: (u32, u32) = (1280, 800);

#[derive(Clone, Debug)]
pub struct QemuConfig {
    pub kernel: PathBuf,
    pub initrd: Option<PathBuf>,
    pub append: String,
    pub accel: Accel,
    /// TCG, one CPU: the guest's clock advances 2 ns per instruction, and in real time while it
    /// sleeps (devices answer in real time: a clock that skips ahead makes their timeouts expire).
    pub icount: bool,
    pub smp: u32,
    pub mem_mb: u32,
    pub display: Display,
    /// GIC version for the `virt` machine. HVF only supports 3; TCG supports 2 and 3.
    pub gic: u32,
    /// Extra raw QEMU arguments (debugging: `-d int -D file`, `-S -s`, ...).
    pub extra: Vec<String>,
    /// virtio-blk disks, in order (`vda`, `vdb`, ...).
    pub drives: Vec<Drive>,
    /// NVMe and SATA disks, beside them.
    pub pc_disks: Vec<PcDisk>,
    /// virtio-gpu scanout size the device boots in.
    pub screen: (u32, u32),
    pub gpu: Gpu,
    pub input: InputDevices,
    /// USB keyboard and mouse as well as `input`'s devices: the test boots exercise both.
    pub usb_extra: bool,
    pub uefi: Option<UefiBoot>,
    /// A virtio-net NIC on QEMU user networking (SLIRP: guest 10.0.2.15/24, gateway and
    /// host loopback 10.0.2.2, DNS proxy 10.0.2.3), with `hostfwd` rules such as
    /// `tcp::8080-:80`. `None`: no NIC.
    pub net: Option<Vec<String>>,
    /// A second NIC beside it, on a user network of its own (10.0.3.0/24): the test boot
    /// moves the network between the two.
    pub second_nic: bool,
    pub bus: Bus,
    /// A virtio-rng entropy device (`--no-rng` removes it to test the kernel failing closed).
    pub rng: bool,
    pub sound: Option<SoundCard>,
}

impl QemuConfig {
    /// Devices beyond the `virt` board's built-ins (PL011, GIC, timer, PSCI).
    /// The virtio devices are always present (also headless: screenshots read the GPU's
    /// scanout); the kernel's virtio driver speaks only the modern (v2) MMIO interface.
    /// `virtio-<kind>-device` or `virtio-<kind>-pci` (`pci_in_mixed`: which bus `--bus mixed`
    /// puts this kind on).
    fn virtio(&self, kind: &str, pci_in_mixed: bool) -> String {
        let pci = match self.bus {
            Bus::Mmio => false,
            Bus::Pci => true,
            Bus::Mixed => pci_in_mixed,
        };
        format!("virtio-{kind}-{}", if pci { "pci" } else { "device" })
    }

    fn devices(&self) -> Vec<String> {
        let mut d: Vec<String> = vec!["-global".into(), "virtio-mmio.force-legacy=false".into()];
        match self.gpu {
            Gpu::Virtio => d.extend([
                "-device".into(),
                format!(
                    "{},xres={},yres={}",
                    self.virtio("gpu", true),
                    self.screen.0,
                    self.screen.1
                ),
            ]),
            Gpu::Ramfb => d.extend(["-device".into(), "ramfb".into()]),
            Gpu::None => {}
        }
        if self.input == InputDevices::Virtio {
            d.extend([
                "-device".into(),
                self.virtio("keyboard", false),
                "-device".into(),
                self.virtio("tablet", true),
            ]);
        }
        if self.input == InputDevices::Usb || self.usb_extra {
            d.extend(usb_input_args());
        }
        if self.rng && self.bus == Bus::Pci {
            d.extend([
                "-device".into(),
                "pcie-root-port,id=rp0,chassis=1".into(),
                "-device".into(),
                "virtio-rng-pci,bus=rp0".into(),
            ]);
        } else if self.rng {
            d.extend(["-device".into(), self.virtio("rng", false)]);
        }
        if let Some(fwd) = &self.net {
            let mut nd = String::from("user,id=n0");
            for f in fwd {
                nd.push_str(",hostfwd=");
                nd.push_str(f);
            }
            d.extend([
                "-netdev".into(),
                nd,
                "-device".into(),
                format!("{},netdev=n0", self.virtio("net", true)),
            ]);
            if self.second_nic {
                d.extend([
                    "-netdev".into(),
                    "user,id=n1,net=10.0.3.0/24".into(),
                    "-device".into(),
                    format!("{},netdev=n1", self.virtio("net", true)),
                ]);
                d.extend(usb_net_args());
            }
        }
        for (i, drv) in self.drives.iter().enumerate() {
            let ro = if drv.read_only { ",readonly=on" } else { "" };
            d.extend([
                "-drive".into(),
                format!(
                    "if=none,id=hd{i},format=raw,file={}{ro}",
                    drv.path.display()
                ),
                "-device".into(),
                format!("{},drive=hd{i}", self.virtio("blk", false)),
            ]);
        }
        d.extend(pc_disk_args(&self.pc_disks));
        if let Some(s) = &self.sound {
            d.extend(s.args(&self.virtio("sound", true)));
        }
        if let Some(u) = &self.uefi {
            d.extend([
                "-drive".into(),
                format!("if=none,id=boot,format=raw,file={}", u.disk.display()),
                "-device".into(),
                format!("{},drive=boot,bootindex=0", self.virtio("blk", false)),
            ]);
        }
        d
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new("qemu-system-aarch64");
        // The host's API keys stay in xtask (the relay, `run --agent-key`): not in QEMU's
        // environment.
        c.env_remove("ANTHROPIC_API_KEY")
            .env_remove("DEEPSEEK_API_KEY");
        // EDK2 hands the OS either ACPI or the device tree, not both: acpi=off makes it
        // install QEMU's device tree (vibeOS does not parse ACPI).
        let acpi = if self.uefi.is_some() { ",acpi=off" } else { "" };
        c.arg("-machine")
            .arg(format!("virt,gic-version={}{acpi}", self.gic));
        match self.accel {
            Accel::Hvf => c.args(["-accel", "hvf", "-cpu", "host"]),
            Accel::Kvm => c.args(["-accel", "kvm", "-cpu", "host"]),
            // QEMU refuses `thread=multi` with `-icount`.
            Accel::Tcg if self.icount => c.args([
                "-accel",
                "tcg,thread=single",
                "-icount",
                "shift=1,sleep=on",
                "-cpu",
                "cortex-a72",
            ]),
            Accel::Tcg => c.args(["-accel", "tcg,thread=multi", "-cpu", "cortex-a72"]),
        };
        c.arg("-smp").arg(self.smp.to_string());
        c.arg("-m").arg(format!("{}M", self.mem_mb));
        c.args([
            "-nodefaults",
            "-no-reboot",
            "-serial",
            "stdio",
            "-monitor",
            "none",
        ]);
        match self.display {
            Display::Headless => c.args(["-display", "none"]),
            // Cocoa sizes the window to the guest mode divided by the screen's backing scale
            // (one guest pixel per device pixel on a Retina screen) and draws 1:1: a 2560x1600
            // guest at 200 % is a sharp 1280x800-point window. zoom-to-fit stays off (on, it
            // makes the window resizable and rescales the image); zoom-interpolation only
            // smooths the picture if the user zooms from the View menu.
            Display::Window if cfg!(target_os = "macos") => {
                c.args(["-display", "cocoa,zoom-to-fit=off,zoom-interpolation=on"])
            }
            Display::Window => c.args(["-display", "default"]),
        };
        if let Some(u) = &self.uefi {
            // The kernel, system image and command line are on the boot disk's ESP. Without
            // a zero boot-menu wait EDK2 shows its front page for 5 s before booting.
            c.args(["-boot", "menu=on,splash-time=0"]);
            c.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                u.code.display()
            ));
            c.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=1,file={}",
                u.vars.display()
            ));
        } else {
            c.arg("-kernel").arg(&self.kernel);
            if let Some(initrd) = &self.initrd {
                c.arg("-initrd").arg(initrd);
            }
            if !self.append.is_empty() {
                c.arg("-append").arg(&self.append);
            }
        }
        c.args(self.devices());
        c.args(&self.extra);
        c
    }
}
