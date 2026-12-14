//! `clock` — relógio, cronômetro e temporizador. Lógica e desenho em `sora-appkit::clock`.

include!("../../../libs/appkit/glue.rs");

struct Clock;

impl sora_sdk::App for Clock {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::clock::Clock::new(), Caps {  settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Clock);
