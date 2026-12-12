//! `degrade` — degradê animado em laço contínuo (o `gradient` original, de 8 quadros, é a amostra
//! de conformidade). Lógica e desenho em `sora-appkit::gradient`.

include!("../../../sdk/sora-appkit/glue.rs");

struct Degrade;

impl sora_sdk::App for Degrade {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::gradient::Gradient::new(), Caps { settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Degrade);
