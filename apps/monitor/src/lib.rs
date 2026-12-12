//! `monitor` — janelas abertas, apps instalados e informações do sistema.
//! Lógica e desenho em `sora-appkit::monitor`.

include!("../../../sdk/sora-appkit/glue.rs");

struct Monitor;

impl sora_sdk::App for Monitor {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::monitor::Monitor::new(), Caps { wm: true, proc: true, settings: true, sysinfo: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Monitor);
