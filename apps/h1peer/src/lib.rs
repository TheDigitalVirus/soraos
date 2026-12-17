//! Lado consumidor do teste ponta a ponta do H1 (ver `h1e2e`): recebe handles de arquivo pelas
//! pontas herdadas, usa o que os direitos permitem e relata ao produtor.

use sora_sdk::{App, file, ipc};

struct Peer;

impl App for Peer {
    fn run() -> Result<(), String> {
        let end = *ipc::inherited().first().ok_or("sem canal herdado")?;

        // 1) Só leitura: lê, não grava, não passa adiante.
        let ro = ipc::recv_file(end, 5000)?.ok_or("faltou o 1º handle")?;
        let lido = ro.read_at(0, 64)?.len();
        let gravar_negado = ro.write_at(0, b"x").is_err();
        let passar_negado = ipc::send_file(end, &ro, file::READ).is_err();

        // 2) Leitura + transfer: devolve ao produtor (sem poder gravar).
        let rt = ipc::recv_file(end, 5000)?.ok_or("faltou o 2º handle")?;
        ipc::send_file(end, &rt, file::READ | file::TRANSFER)?;

        let msg = format!(
            "leu {lido}; gravar {}; passar sem transfer {}; devolveu com transfer",
            if gravar_negado { "negado" } else { "PERMITIDO" },
            if passar_negado { "negado" } else { "PERMITIDO" },
        );
        ipc::send(end, msg.as_bytes())
    }
}

sora_sdk::export_app!(Peer);
