//! `cargo xtask venus-probe` (C8): sobe o kernel no modo `venus` com uma
//! virtio-gpu 3D (`virtio-gpu-gl-pci,venus=true,blob=true`) e diz se o QEMU
//! desta máquina dá Vulkan paravirtualizado (Venus) ao convidado.
//!
//! A virtio-gpu com GL precisa de uma tela com OpenGL ≥ 3.0 (ou GLES 3) no
//! host, porque o virglrenderer sempre sobe também o renderizador OpenGL.
//! Qual variante funciona depende do driver, então a sonda tenta várias em
//! ordem (`DISPLAYS`) enquanto o QEMU recusar antes do boot; com
//! `SORA_VENUS_DISPLAY` tenta só a escolhida. O VGA padrão continua lá para o
//! console do kernel.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::uefi::{self, Firmware};
use crate::image;

/// Telas tentadas, em ordem: perfil core, GLES (ANGLE no Windows), GTK e o
/// contexto de compatibilidade.
#[cfg(not(target_os = "linux"))]
const DISPLAYS: &[&str] = &["sdl,gl=core", "sdl,gl=es", "gtk,gl=on", "sdl,gl=on"];
/// No Linux (inclusive WSL) o OpenGL vai por software (`LIBGL_ALWAYS_SOFTWARE`,
/// llvmpipe), como o Vulkan (lavapipe). No WSL só `gtk,gl=on` funcionou
/// (o `egl-headless` não acha render node e a SDL não dá OpenGL ≥ 3.0).
#[cfg(target_os = "linux")]
const DISPLAYS: &[&str] = &["gtk,gl=on", "egl-headless", "sdl,gl=core", "sdl,gl=on"];
/// Prazo de uma tentativa.
const ATTEMPT_SECS: u64 = 90;

/// Uma tentativa: o resultado da sonda (`None` se o kernel não respondeu),
/// o status do QEMU e o stderr dele.
type Attempt = (Option<String>, Option<i32>, Vec<String>);

pub fn run(fw: Firmware) -> Result<()> {
    let images = image::build_images()?;
    let kernel = match fw {
        Firmware::Uefi => images.uefi.clone(),
        Firmware::Bios => images.bios.clone(),
    };
    let chosen = std::env::var("SORA_VENUS_DISPLAY").ok();
    let displays: Vec<String> = match &chosen {
        Some(d) => vec![d.clone()],
        None => DISPLAYS.iter().map(|d| d.to_string()).collect(),
    };
    let mut last = (None, None, Vec::new());
    let mut stderr_all = Vec::new();
    for display in &displays {
        last = attempt(fw, &kernel, display)?;
        stderr_all.extend(last.2.iter().cloned());
        if last.0.is_some() {
            eprintln!("venus-probe: tela que funcionou: {display}");
            break;
        }
        eprintln!("venus-probe: o QEMU não subiu com {display}");
    }
    report(last.0.as_deref(), last.1, &stderr_all)
}

fn attempt(fw: Firmware, kernel: &std::path::Path, display: &str) -> Result<Attempt> {
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-m", "1G", "-serial", "stdio", "-no-reboot", "-smp", "2"]);
    cmd.args(["-cpu", "qemu64,+smep,+smap,+rdrand"]);
    cmd.args(["-display", display]);
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    cmd.args([
        "-device",
        "virtio-gpu-gl-pci,blob=true,hostmem=256M,venus=true",
    ]);
    cmd.arg("-drive").arg(format!(
        "if=none,id=boot,format=raw,file={}",
        kernel.display()
    ));
    cmd.args(["-device", "ide-hd,drive=boot,bus=ide.0,bootindex=0"]);
    cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=venus"]);
    uefi::add_firmware(&mut cmd, fw)?;
    if cfg!(target_os = "linux") && std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
        cmd.env("LIBGL_ALWAYS_SOFTWARE", "1");
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    eprintln!("venus-probe: QEMU com virtio-gpu-gl-pci,venus=true (tela {display})");
    let mut child = cmd
        .spawn()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;
    let (tx, rx) = mpsc::channel::<(bool, String)>();
    for (is_err, pipe) in [
        (
            false,
            Box::new(child.stdout.take().expect("stdout")) as Box<dyn std::io::Read + Send>,
        ),
        (true, Box::new(child.stderr.take().expect("stderr"))),
    ] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let _ = tx.send((is_err, line));
            }
        });
    }
    drop(tx);
    let start = Instant::now();
    let mut result = None;
    let mut qemu_err = Vec::new();
    loop {
        while let Ok((is_err, l)) = rx.try_recv() {
            if is_err {
                eprintln!("    qemu: {l}");
                let fatal = l.contains("could not be initialized");
                qemu_err.push(l);
                if fatal && result.is_none() {
                    // Depois disso o QEMU às vezes fica parado: não espera.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok((None, None, qemu_err));
                }
            } else if let Some(r) = l.strip_prefix("VENUS ") {
                eprintln!("    | {l}");
                if let Some(v) = r.strip_prefix("resultado ") {
                    result = Some(v.trim().to_string());
                }
            }
        }
        if let Some(st) = child.try_wait()? {
            while let Ok((is_err, l)) = rx.recv_timeout(Duration::from_millis(200)) {
                if is_err {
                    eprintln!("    qemu: {l}");
                    qemu_err.push(l);
                } else if let Some(v) = l.strip_prefix("VENUS resultado ") {
                    eprintln!("    | {l}");
                    result = Some(v.trim().to_string());
                }
            }
            return Ok((result, st.code(), qemu_err));
        }
        if start.elapsed() > Duration::from_secs(ATTEMPT_SECS) {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("venus-probe: sem resposta em {ATTEMPT_SECS} s com {display}");
            qemu_err.push(format!("tempo esgotado com {display}"));
            return Ok((result, None, qemu_err));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn report(result: Option<&str>, code: Option<i32>, qemu_err: &[String]) -> Result<()> {
    let msg = match result {
        Some("ok") => {
            eprintln!(
                "\n== Venus: OK — o host criou um contexto Venus; a C8 pode rodar nesta máquina"
            );
            return Ok(());
        }
        Some("sem-contexto") => {
            "o host anuncia o Venus, mas não conseguiu criar o contexto (virglrenderer sem o \
             servidor do Venus, ou o driver Vulkan do host não tem as extensões que ele exige)"
        }
        Some("sem-venus") => {
            "a virtio-gpu tem 3D, mas o host não anuncia o capset Venus (virglrenderer \
             compilado sem Venus, ou o Venus não iniciou)"
        }
        Some("sem-3d") => "a virtio-gpu não ofereceu 3D (virgl) ao convidado",
        Some("sem-gpu") => "o convidado não achou a virtio-gpu",
        Some(other) => {
            eprintln!("\n== Venus: resultado {other}");
            bail!("sonda do Venus: {other}");
        }
        None if qemu_err
            .iter()
            .any(|l| l.contains("Render server support was not enabled")) =>
        {
            "o virglrenderer deste QEMU foi compilado sem o servidor do Venus (render server); \
             só um QEMU/virglrenderer com Venus resolve (no Linux: virglrenderer com \
             -Dvenus=true)"
        }
        None if !qemu_err.is_empty() => {
            "o QEMU recusou a configuração antes do boot em todas as telas tentadas (veja as \
             linhas `qemu:` acima): o host não deu um contexto OpenGL ≥ 3.0 / GLES 3"
        }
        None => "o kernel não respondeu",
    };
    eprintln!("\n== Venus: não disponível — {msg} (QEMU saiu com {code:?})");
    bail!("Venus indisponível nesta máquina")
}
