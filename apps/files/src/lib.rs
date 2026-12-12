//! `files` — navega pela pasta pessoal. Lógica e desenho em `sora-appkit::files`.

include!("../../../sdk/sora-appkit/glue.rs");

struct Files;

impl sora_sdk::App for Files {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::files::Files::new(), Caps { fs: true, proc: true, settings: true, sysinfo: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Files);
