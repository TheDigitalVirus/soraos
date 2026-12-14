//! `notes` — notas na pasta pessoal (`notas/`). Lógica e desenho em `sora-appkit::notes`.

include!("../../../libs/appkit/glue.rs");

struct Notes;

impl sora_sdk::App for Notes {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::notes::Notes::new(), Caps { fs: true, settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Notes);
