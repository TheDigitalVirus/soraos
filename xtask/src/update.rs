//! `cargo xtask update-test` (C9): vários boots curtos (modo `upd` do kernel)
//! sobre o **mesmo** disco do sistema A/B, provando a atualização, as recusas
//! e o rollback automático. Termina com `GATE UPD rollback ok`.
//!
//! Roteiro (geração 1 no slot A):
//! - (1) atualização da geração 2 → instalada no B;
//! - (2) boot no B; atualização assinada com outra chave → recusada;
//! - (3) atualização com um arquivo alterado → recusada;
//! - (4) a mesma geração 2 de novo → recusada (anti-rollback);
//! - (5) geração 3 que "trava" no boot (`/etc/bootfail`) → instalada no A;
//! - (6 a 8) três boots no A sem confirmar;
//! - (9) sem tentativas, volta sozinho ao B (rollback);
//! - (10) geração 4 → instalada no A;
//! - (11) o slot A é corrompido no disco → não verifica, volta ao B.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::image::{self, GENERATION};
use crate::uefi::{self, Firmware};
use crate::root;

struct Step {
    what: &'static str,
    update: Option<PathBuf>,
    expect: Vec<String>,
    /// O boot termina em falha (QEMU sai com 35).
    fails: bool,
}

fn boot_line(slot: char, generation: u64, fallback: bool) -> String {
    format!(
        "UPD boot slot={slot} gen={generation} fallback={}",
        fallback as u8
    )
}

/// Um boot no modo `upd`; devolve as linhas da serial e se terminou bem.
fn boot(
    fw: Firmware,
    kernel_img: &Path,
    sys: &Path,
    update: Option<&Path>,
) -> Result<(Vec<String>, bool)> {
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-m", "512M", "-serial", "stdio", "-no-reboot", "-smp", "4"]);
    cmd.args(["-cpu", "qemu64,+smep,+smap,+rdrand", "-display", "none"]);
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    cmd.arg("-drive").arg(format!(
        "if=none,id=boot,format=raw,file={}",
        kernel_img.display()
    ));
    cmd.args(["-device", "ide-hd,drive=boot,bus=ide.0,bootindex=0"]);
    cmd.arg("-drive")
        .arg(format!("if=none,id=sys,format=raw,file={}", sys.display()));
    cmd.args(["-device", "virtio-blk-pci,drive=sys"]);
    if let Some(u) = update {
        cmd.arg("-drive").arg(format!(
            "if=none,id=upd,format=raw,readonly=on,file={}",
            u.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=upd"]);
    }
    cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=upd"]);
    uefi::add_firmware(&mut cmd, fw)?;
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd
        .spawn()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;
    let out = child.stdout.take().expect("stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let start = Instant::now();
    let mut lines = Vec::new();
    loop {
        while let Ok(l) = rx.try_recv() {
            if l.starts_with("UPD") || l.starts_with("sysimg:") {
                eprintln!("    | {l}");
            }
            lines.push(l);
        }
        if let Some(st) = child.try_wait()? {
            while let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
                lines.push(l);
            }
            return Ok((lines, st.code() == Some(33)));
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            bail!("o boot passou de 180 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Inverte um byte dentro do maior arquivo da imagem.
pub(crate) fn tamper(img: &mut [u8], key: &[u8; 32]) -> Result<()> {
    let (_, entries) =
        sora_sysimg::verify_image(img, &[*key]).map_err(|e| anyhow::anyhow!(e.message()))?;
    let e = entries
        .iter()
        .max_by_key(|e| e.len)
        .context("imagem vazia")?;
    img[(e.offset + e.len / 2) as usize] ^= 0xFF;
    Ok(())
}

pub fn run(fw: Firmware) -> Result<()> {
    let images = image::build_images()?;
    let files = image::sysimg_files()?;
    let seed = crate::sysimg::seed()?;
    let key = sora_sysimg::public_key(&seed);
    let dir = root().join("target/soraos/updtest");
    std::fs::create_dir_all(&dir)?;
    let sys = dir.join("sys.img");
    std::fs::copy(&images.sys_ab, &sys).context("copiando o disco A/B")?;
    let write = |name: &str, img: Vec<u8>| -> Result<PathBuf> {
        let p = dir.join(name);
        std::fs::write(&p, img)?;
        Ok(p)
    };
    let g = GENERATION;
    let gen2 = write("gen2.img", crate::sysimg::image(&files, g + 1, &seed))?;
    let foreign = write(
        "chave-estranha.img",
        crate::sysimg::image(&files, g + 2, &[0x5A; 32]),
    )?;
    let mut altered = crate::sysimg::image(&files, g + 2, &seed);
    tamper(&mut altered, &key)?;
    let altered = write("alterada.img", altered)?;
    let mut failing = files.clone();
    failing.push(("/etc/bootfail".into(), b"o boot trava aqui\n".to_vec()));
    failing.sort_by(|a, b| a.0.cmp(&b.0));
    let gen3 = write(
        "gen3-falha.img",
        crate::sysimg::image(&failing, g + 2, &seed),
    )?;
    let gen4 = write("gen4.img", crate::sysimg::image(&files, g + 3, &seed))?;

    let (a, b) = ('A', 'B');
    let step = |what, update: Option<&PathBuf>, expect: Vec<String>, fails| Step {
        what,
        update: update.cloned(),
        expect,
        fails,
    };
    let confirmed = || "UPD confirmado".to_string();
    let none = || "UPD install nenhuma".to_string();
    let mut steps = vec![
        step(
            "instala a geração 2 no slot B",
            Some(&gen2),
            vec![
                boot_line(a, g, false),
                format!("UPD install ok slot=B gen={}", g + 1),
                confirmed(),
            ],
            false,
        ),
        step(
            "boot no B; recusa outra chave",
            Some(&foreign),
            vec![
                boot_line(b, g + 1, false),
                "UPD install recusada: assinada por uma chave desconhecida".into(),
                confirmed(),
            ],
            false,
        ),
        step(
            "recusa arquivo alterado",
            Some(&altered),
            vec![
                boot_line(b, g + 1, false),
                "UPD install recusada: hash não confere".into(),
            ],
            false,
        ),
        step(
            "recusa a mesma geração (anti-rollback)",
            Some(&gen2),
            vec![
                boot_line(b, g + 1, false),
                "UPD install recusada: a atualização não é mais nova que o sistema atual".into(),
            ],
            false,
        ),
        step(
            "instala a geração 3 (que trava) no A",
            Some(&gen3),
            vec![
                boot_line(b, g + 1, false),
                format!("UPD install ok slot=A gen={}", g + 2),
                confirmed(),
            ],
            false,
        ),
    ];
    for i in 1..=3 {
        let what = [
            "A falha (tentativa 1)",
            "A falha (tentativa 2)",
            "A falha (tentativa 3)",
        ][i - 1];
        steps.push(step(
            what,
            None,
            vec![
                boot_line(a, g + 2, false),
                none(),
                "UPD falha simulada".into(),
            ],
            true,
        ));
    }
    steps.push(step(
        "sem tentativas: rollback para o B",
        None,
        vec![boot_line(b, g + 1, true), none(), confirmed()],
        false,
    ));
    steps.push(step(
        "instala a geração 4 no A",
        Some(&gen4),
        vec![
            boot_line(b, g + 1, true),
            format!("UPD install ok slot=A gen={}", g + 3),
            confirmed(),
        ],
        false,
    ));
    let corrupt_index = steps.len();
    steps.push(step(
        "slot A corrompido no disco: volta para o B",
        None,
        vec![
            "sysimg: slot A não verifica".into(),
            boot_line(b, g + 1, true),
            none(),
            confirmed(),
        ],
        false,
    ));

    let boot_img = match fw {
        Firmware::Uefi => &images.uefi,
        Firmware::Bios => &images.bios,
    };
    for (n, s) in steps.iter().enumerate() {
        if n == corrupt_index {
            // Um byte do índice do slot A, direto no arquivo do disco.
            let mut disk = std::fs::read(&sys)?;
            let c = sora_sysimg::boot::Control::parse(&disk[..512])
                .map_err(|e| anyhow::anyhow!(e))?
                .context("disco sem bloco de controle")?;
            let at = (c.slots[0].offset * 512 + 512 + 10) as usize;
            disk[at] ^= 0xFF;
            std::fs::write(&sys, disk)?;
        }
        eprintln!("xtask: update-test {}/{}: {}", n + 1, steps.len(), s.what);
        let (lines, ok) = boot(fw, boot_img, &sys, s.update.as_deref())?;
        let mut at = 0;
        for want in &s.expect {
            match lines[at..].iter().position(|l| l.contains(want.as_str())) {
                Some(k) => at += k + 1,
                None => bail!(
                    "update-test passo {} ({}): faltou \"{want}\"",
                    n + 1,
                    s.what
                ),
            }
        }
        if ok == s.fails {
            bail!(
                "update-test passo {} ({}): o boot {} e não devia",
                n + 1,
                s.what,
                if ok { "terminou bem" } else { "falhou" }
            );
        }
    }
    println!("GATE UPD rollback ok");
    eprintln!("== update-test {fw:?}: {} boots ok", steps.len());
    Ok(())
}
