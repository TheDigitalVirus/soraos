//! `editor` — editor de texto em janela (pasta pessoal). Lógica e desenho em `sora-appkit::editor`.
//! O editor de terminal continua sendo o app `edit`.

include!("../../../sdk/sora-appkit/glue.rs");

struct Editor;

impl sora_sdk::App for Editor {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::editor::Editor::new(), Caps { fs: true, proc: true, settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Editor);
