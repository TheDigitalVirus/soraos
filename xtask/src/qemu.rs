//! Linha de comando do QEMU e execução interativa.

use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::image::{Images, build_images};
use crate::netserve::{SOCK_LISTEN_PORT, start_echo_server, start_sock_client, start_udp_echo_server, start_update_server};
use crate::uefi::{Firmware, add_firmware};

/// Porta do monitor do QEMU nos gates do perfil hardware.
pub(crate) const MONITOR_PORT: u16 = 4446;

/// Aperta (e solta) uma tecla pelo monitor do QEMU (`sendkey`).
pub(crate) fn send_key(key: &str) {
    use std::io::Write;
    for _ in 0..20 {
        if let Ok(mut m) = std::net::TcpStream::connect(("127.0.0.1", MONITOR_PORT)) {
            let _ = m.write_all(format!("sendkey {key}\n").as_bytes());
            // Dá tempo ao monitor de ler antes de fechar.
            std::thread::sleep(Duration::from_millis(300));
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("xtask: aviso: monitor do QEMU indisponível na porta {MONITOR_PORT}");
}

/// Que máquina o QEMU simula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Tudo dos gates: discos virtio (sysimg, rascunho, dados), rede, teclado
    /// e tablet virtio, mais SATA, NVMe e USB.
    Full,
    /// Um "PC comum" (C11a): só o pendrive de boot (com a sysimg no ramdisk),
    /// SATA, NVMe, USB e teclado PS/2 — nenhum dispositivo virtio.
    Hardware,
    /// Só para ver e usar o sistema (`cargo xtask desktop`): o caminho de um PC comum (sem gates,
    /// `/sys` do ramdisk, desktop direto) mais o disco de dados persistente, a rede e o mouse absoluto.
    Desktop,
}

pub(crate) fn qemu_command(fw: Firmware, images: &Images, gui: bool, profile: Profile) -> Result<Command> {
    let full = profile == Profile::Full;
    let desktop = profile == Profile::Desktop;
    start_echo_server();
    start_udp_echo_server();
    start_sock_client();
    crate::tls::start_servers(images.updsrv.clone());
    start_update_server(images.updsrv.clone());
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-m", "512M", "-serial", "stdio", "-no-reboot"]);
    // No Windows o slirp do QEMU não repassa a recusa (RST) de uma porta fechada do loopback:
    // o guest só vê "tempo esgotado". O kernel aceita isso no gate `NET sock tcp` (ver selftest).
    if cfg!(windows) {
        cmd.args(["-fw_cfg", "name=opt/soraos/host,string=windows"]);
    }
    // SMP (C10e): 4 CPUs; o kernel acorda as outras três (gate `SMP boot`).
    cmd.args(["-smp", "4"]);
    // SMEP/SMAP para o gate `CPU smep smap` (o modelo padrão qemu64 não tem);
    // RDRAND para semear o gerador aleatório do kernel (`rng.rs`).
    cmd.args(["-cpu", "qemu64,+smep,+smap,+rdrand"]);
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    if !gui {
        cmd.args(["-display", "none"]);
    }
    // Disco de boot com bootindex explícito: o firmware não deve tentar
    // inicializar pelos discos virtio.
    let boot = match fw {
        Firmware::Uefi => &images.uefi,
        Firmware::Bios => &images.bios,
    };
    cmd.arg("-drive").arg(format!(
        "if=none,id=boot,format=raw,file={}",
        boot.display()
    ));
    // Barramento IDE explícito: com a controladora AHCI presente, o disco de
    // boot continua no IDE da placa (PIIX).
    cmd.args(["-device", "ide-hd,drive=boot,bus=ide.0,bootindex=0"]);
    // Dispositivos virtio (C3a): disco do sistema A/B (C9; `snapshot=on`: o
    // que o kernel grava nele — bloco de controle, slot B — some ao desligar),
    // rascunho, dados, atualização, rede, teclado.
    if full {
        cmd.arg("-drive").arg(format!(
            "if=none,id=sys,format=raw,snapshot=on,file={}",
            images.sys_ab.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=sys"]);
        cmd.arg("-drive").arg(format!(
            "if=none,id=scratch,format=raw,file={}",
            images.scratch.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=scratch"]);
        // Disco de dados sora-fs, persistente: montado em /data.
        cmd.arg("-drive").arg(format!(
            "if=none,id=data,format=raw,file={}",
            images.data.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=data"]);
        // Atualização à espera (gate `UPD install`).
        cmd.arg("-drive").arg(format!(
            "if=none,id=upd,format=raw,readonly=on,file={}",
            images.update.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=upd"]);
    }
    if desktop {
        // Disco de dados sora-fs persistente (o mesmo do perfil completo): o que se salva fica.
        cmd.arg("-drive").arg(format!("if=none,id=data,format=raw,file={}", images.data.display()));
        cmd.args(["-device", "virtio-blk-pci,drive=data"]);
    }
    // Disco de conformance da A3 (GPT, `SORACONF`), num disco NVMe (C10b).
    // Como no SATA, `snapshot=on` mantém o arquivo intocado.
    cmd.arg("-drive").arg(format!(
        "if=none,id=conf,format=raw,snapshot=on,file={}",
        images.conf.display()
    ));
    cmd.args(["-device", "nvme,serial=SORANVME,drive=conf"]);
    // Disco de resgate de teste (MBR: FAT32, ext4, NTFS), somente leitura, num
    // disco SATA de uma controladora AHCI (C10a) — como um HD de verdade.
    cmd.arg("-drive").arg(format!(
        // `ide-hd` não aceita disco somente leitura: `snapshot=on` mantém o
        // arquivo intocado (escritas, que o driver nem tem, iriam para uma
        // cópia temporária).
        "if=none,id=resc,format=raw,snapshot=on,file={}",
        images.resc.display()
    ));
    cmd.args(["-device", "ahci,id=ahci0"]);
    cmd.args(["-device", "ide-hd,drive=resc,bus=ahci0.0"]);
    // Discos em branco para os gates de escrita (I5d): um SATA (ahci0.1) e um NVMe.
    // `snapshot=on`: o arquivo nunca muda, as escritas vão para uma cópia temporária.
    cmd.arg("-drive").arg(format!(
        "if=none,id=wsata,format=raw,snapshot=on,file={}",
        images.wsata.display()
    ));
    cmd.args(["-device", "ide-hd,drive=wsata,bus=ahci0.1"]);
    // Disco em branco de 240 MiB para o instalador (I5f): `sd2`, na porta ahci0.2.
    cmd.arg("-drive").arg(format!(
        "if=none,id=inst,format=raw,snapshot=on,file={}",
        images.inst.display()
    ));
    cmd.args(["-device", "ide-hd,drive=inst,bus=ahci0.2"]);
    cmd.arg("-drive").arg(format!(
        "if=none,id=wnvme,format=raw,snapshot=on,file={}",
        images.wnvme.display()
    ));
    cmd.args(["-device", "nvme,serial=SORAWNVM,drive=wnvme"]);
    // Pendrive USB de teste (C10c): controladora xHCI + `usb-storage`.
    cmd.arg("-drive").arg(format!(
        "if=none,id=usbstick,format=raw,snapshot=on,file={}",
        images.usb.display()
    ));
    // virtio-rng (U5a): entropia de hardware para o gerador do kernel (gate `RNG virtio`).
    cmd.args(["-device", "virtio-rng-pci"]);
    cmd.args(["-device", "qemu-xhci,id=xhci"]);
    cmd.args(["-device", "usb-storage,bus=xhci.0,drive=usbstick"]);
    // Teclado USB (C11b) atrás de um hub (C11c), na porta 1 dele. No perfil
    // hardware é o teclado "do PC" (o QEMU manda as teclas para o último
    // teclado criado: este, e não o PS/2).
    cmd.args(["-device", "usb-hub,bus=xhci.0,port=3"]);
    cmd.args(["-device", "usb-kbd,bus=xhci.0,port=3.1"]);
    if full || desktop {
        let netdev = format!("user,id=n0,hostfwd=tcp:127.0.0.1:{SOCK_LISTEN_PORT}-:{SOCK_LISTEN_PORT}");
        cmd.args([
            "-netdev",
            netdev.as_str(),
            "-device",
            "virtio-net-pci,netdev=n0",
        ]);
        if full {
            cmd.args(["-device", "virtio-keyboard-pci"]);
        }
        // Ponteiro absoluto (C6b): o cursor do Core segue o mouse da janela do QEMU.
        cmd.args(["-device", "virtio-tablet-pci"]);
    }
    add_firmware(&mut cmd, fw)?;
    Ok(cmd)
}

/// Executa interativamente.
pub fn qemu(fw: Firmware, gui: bool, profile: Profile) -> Result<()> {
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, gui, profile)?;
    // Avisa o kernel (fw_cfg) como seguir: perfil completo → gates e depois o
    // shell no teclado; perfil hardware → o mesmo caminho de um PC de verdade.
    let mode = match profile {
        Profile::Full => "interactive",
        Profile::Hardware | Profile::Desktop => "hardware",
    };
    cmd.args(["-fw_cfg", &format!("name=opt/soraos/mode,string={mode}")]);
    eprintln!("xtask: $ {cmd:?}");
    let st = cmd
        .status()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;
    // 33 = sucesso via isa-debug-exit
    eprintln!("xtask: qemu terminou: {st}");
    Ok(())
}
