//! Build, imagens e QEMU do SORAOS Core.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::image::{Images, build_images};
use crate::qemu::{MONITOR_PORT, Profile, qemu_command, send_key};
use crate::root;
use crate::uefi::Firmware;

/// Sem nenhuma linha nova na serial por este tempo = travou.
const GATE_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Teto do boot de verificação inteiro.
const GATE_TOTAL_TIMEOUT: Duration = Duration::from_secs(900);


fn expected_gates(profile: Profile) -> Result<BTreeSet<String>> {
    let file = match profile {
        Profile::Full => "kernel/gates.txt",
        Profile::Hardware | Profile::Desktop => "kernel/gates-hw.txt",
    };
    let src = std::fs::read_to_string(root().join(file))?;
    Ok(src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect())
}

/// Boot sem janela, lê a serial e confere os gates.
pub fn gates(fw: Firmware) -> Result<()> {
    run_gates(fw, Profile::Full)
}

/// Gates do perfil hardware (`kernel/gates-hw.txt`): boot sem virtio, `/sys` do
/// ramdisk, `/data` na memória, shell roteirizado.
pub fn gates_hw(fw: Firmware) -> Result<()> {
    run_gates(fw, Profile::Hardware)
}

fn run_gates(fw: Firmware, profile: Profile) -> Result<()> {
    let expected = expected_gates(profile)?;
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, false, profile)?;
    if profile == Profile::Hardware {
        cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=hwcheck"]);
        // Monitor do QEMU: o gate `HW usb keyboard` aperta uma tecla por ele.
        cmd.args([
            "-monitor",
            &format!("tcp:127.0.0.1:{MONITOR_PORT},server,nowait"),
        ]);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    eprintln!("xtask: gates {fw:?}: $ {cmd:?}");
    let mut child = cmd
        .spawn()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;

    let stdout = child.stdout.take().expect("stdout com pipe");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut passed = BTreeSet::new();
    // (gate, instante em que chegou): o custo de um gate é o intervalo desde o anterior.
    let mut stamps: Vec<(String, Duration)> = Vec::new();
    let mut failed = Vec::new();
    let mut done = false;
    let started = Instant::now();
    let mut last_line = Instant::now();

    while last_line.elapsed() < GATE_IDLE_TIMEOUT && started.elapsed() < GATE_TOTAL_TIMEOUT {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                last_line = Instant::now();
                let line = line.trim_end_matches('\r').to_string();
                println!("  | {line}");
                if line == "GATES DONE" {
                    done = true;
                    break;
                }
                if line == "KEYWAIT usb" {
                    send_key("s");
                }
                if let Some(rest) = line.strip_prefix("GATE ") {
                    if let Some(name) = rest.strip_suffix(" ok") {
                        passed.insert(name.to_string());
                        stamps.push((name.to_string(), started.elapsed()));
                    } else if let Some((name, reason)) = rest.split_once(" FAIL: ") {
                        failed.push(format!("{name}: {reason}"));
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if child.try_wait()?.is_some() {
                    // QEMU saiu; drena o que restar
                    while let Ok(line) = rx.try_recv() {
                        println!("  | {line}");
                    }
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Espera o QEMU sair sozinho (isa-debug-exit); se não sair, mata.
    let exit = wait_or_kill(&mut child, Duration::from_secs(5))?;

    report_times(&stamps);
    let missing: Vec<_> = expected.difference(&passed).cloned().collect();
    println!(
        "\n== gates {fw:?} {profile:?}: {}/{} ok (em {:.0?})",
        passed.intersection(&expected).count(),
        expected.len(),
        started.elapsed()
    );
    for f in &failed {
        println!("   FAIL    {f}");
    }
    for m in &missing {
        println!("   AUSENTE {m}");
    }
    if !done {
        println!(
            "   o kernel não emitiu 'GATES DONE' ({:?} sem saída na serial, teto de {GATE_TOTAL_TIMEOUT:?}, ou travamento)",
            GATE_IDLE_TIMEOUT
        );
    }
    if let Some(code) = exit {
        // isa-debug-exit: (0x10 << 1) | 1 = 33 → sucesso
        if code != 33 {
            println!("   QEMU saiu com código {code} (esperado 33)");
        }
    }

    if failed.is_empty() && missing.is_empty() && done && exit == Some(33) {
        Ok(())
    } else {
        bail!("gates {fw:?} {profile:?} falharam")
    }
}

fn wait_or_kill(child: &mut std::process::Child, grace: Duration) -> Result<Option<i32>> {
    let until = Instant::now() + grace;
    while Instant::now() < until {
        if let Some(st) = child.try_wait()? {
            return Ok(st.code());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(None)
}

/// Boot real (perfil hardware, sem gates) sem janela: mostra as linhas `[perf]` do kernel (tempo até o primeiro
/// quadro do desktop e RAM em uso com o desktop parado) e encerra o QEMU.
pub fn perf(fw: Firmware) -> Result<()> {
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, false, Profile::Hardware)?;
    cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=hardware"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().context("iniciando qemu-system-x86_64 (está instalado?)")?;
    let stdout = child.stdout.take().expect("stdout com pipe");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let mut done = false;
    while started.elapsed() < Duration::from_secs(300) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                let line = line.trim_end_matches('\r');
                if line.contains("[perf]") {
                    println!("{line}");
                }
                if line == "PERF done" {
                    done = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if !done {
        bail!("o kernel não terminou as medidas em 300 s");
    }
    Ok(())
}

/// Tempo gasto por gate (intervalo desde o gate anterior): grava `target/gate-times.txt` e mostra
/// os 15 mais lentos, para saber onde está o tempo do boot de verificação.
fn report_times(stamps: &[(String, Duration)]) {
    let mut rows: Vec<(Duration, &str, Duration)> = Vec::new();
    let mut prev = Duration::ZERO;
    for (name, at) in stamps {
        rows.push((at.saturating_sub(prev), name, *at));
        prev = *at;
    }
    let mut txt = String::new();
    for (cost, name, at) in &rows {
        txt.push_str(&format!("{:>7.1}s  em {:>6.1}s  {name}\n", cost.as_secs_f64(), at.as_secs_f64()));
    }
    let _ = std::fs::write(root().join("target/gate-times.txt"), txt);
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    println!("\n== gates mais lentos (intervalo desde o gate anterior; tudo em target/gate-times.txt)");
    for (cost, name, at) in rows.iter().take(15) {
        println!("   {:>6.1}s  (em {:>5.0}s)  {name}", cost.as_secs_f64(), at.as_secs_f64());
    }
}
