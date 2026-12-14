//! `calc` — calculadora (teclado e mouse). Lógica e desenho em `sora-appkit::calc`.

include!("../../../libs/appkit/glue.rs");

struct Calc;

impl sora_sdk::App for Calc {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::calc::Calc::new(), Caps {  settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Calc);
