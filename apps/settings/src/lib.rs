//! `settings` — tema, fuso/relógio e layout do teclado. Lógica e desenho em `sora-appkit::settings`.

include!("../../../libs/appkit/glue.rs");

struct Settings;

impl sora_sdk::App for Settings {
    fn run() -> Result<(), String> {
        run_window(
            sora_appkit::settings::Settings::new(),
            Caps { wm: true, proc: true, settings: true, ..Caps::default() },
        )
    }
}

sora_sdk::export_app!(Settings);
