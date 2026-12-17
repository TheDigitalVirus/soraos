//! Teste ponta a ponta do H1 (handles pelo IPC) com dois apps reais feitos com o SDK.
//!
//! Este é o produtor: cria um arquivo, entrega ao `h1peer` um handle só de leitura e outro de
//! leitura + `transfer`, e confere o que o outro lado conseguiu e não conseguiu fazer. Roda igual
//! nas duas edições (no Core é o gate `CONF h1e`).

use sora_sdk::{App, file, fs, ipc, log, proc};

const PATH: &str = "h1e2e.txt";
const DADOS: &[u8] = b"dados do produtor";

struct E2e;

fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(format!("falhou: {what}")) }
}

impl App for E2e {
    fn run() -> Result<(), String> {
        let (a, b) = ipc::channel()?;
        let f = file::File::open(PATH, file::READ | file::WRITE | file::DUP | file::TRANSFER, true)?;
        f.write_at(0, DADOS)?;

        // 1) só leitura; 2) leitura + transfer (o filho devolve este pelo mesmo canal).
        ipc::send_file(a, &f, file::READ)?;
        ipc::send_file(a, &f, file::READ | file::TRANSFER)?;
        let pid = proc::spawn("h1peer", &[], &[b])?;

        // O filho devolve o handle de leitura + transfer e depois relata.
        let back = ipc::recv_file(a, 5000)?.ok_or("o filho não devolveu o handle")?;
        check(back.read_at(0, 64)? == DADOS, "ler o handle devolvido")?;
        check(back.write_at(0, b"x").is_err(), "o handle devolvido não grava")?;

        let report = ipc::recv(a, 5000)?.ok_or("o filho não relatou")?;
        let report = String::from_utf8_lossy(&report).into_owned();
        check(
            report == "leu 17; gravar negado; passar sem transfer negado; devolveu com transfer",
            &report,
        )?;

        // O arquivo continua intacto e o filho terminou bem.
        check(f.read_at(0, 64)? == DADOS, "arquivo intacto")?;
        match proc::wait(pid, 5000) {
            Some(Ok(())) => {}
            other => return Err(format!("filho: {other:?}")),
        }
        drop(back);
        drop(f);
        fs::remove(PATH)?;
        log::info("e2e h1 ok");
        Ok(())
    }
}

sora_sdk::export_app!(E2e);
