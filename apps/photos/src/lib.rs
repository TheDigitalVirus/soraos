//! `photos` — visualizador de BMP, PNG e PPM/PGM. Lógica e desenho em `sora-appkit::photos`.

include!("../../../libs/appkit/glue.rs");

struct Photos;

impl sora_sdk::App for Photos {
    fn run() -> Result<(), String> {
        run_window(sora_appkit::photos::Photos::new(), Caps { fs: true, settings: true, ..Caps::default() })
    }
}

sora_sdk::export_app!(Photos);
