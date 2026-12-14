//! `terminal` — janela de terminal que roda o `sh --stdio` por pipes. Grade e ANSI em `sora-term`,
//! disciplina de linha e desenho em `sora-appkit::terminal`.
//!
//! `terminal --selftest` (gates): ao fechar, espera o `sh` imprimir uma linha `fim` e registra a tela.

include!("../../../libs/appkit/glue.rs");

struct TerminalApp;

impl sora_sdk::App for TerminalApp {
    fn run() -> Result<(), String> {
        run_window(
            sora_appkit::terminal::Terminal::new(),
            Caps { proc: true, ipc: true, settings: true, ..Caps::default() },
        )
    }
}

sora_sdk::export_app!(TerminalApp);
