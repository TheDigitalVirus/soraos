//! `installer` — instalador gráfico do Core (I5g). Tela em `sora-appkit::installer`; quem instala é o
//! programa `install`, rodado como filho (`proc` + `ipc`).

include!("../../../libs/appkit/glue.rs");

struct InstallerApp;

impl sora_sdk::App for InstallerApp {
    fn run() -> Result<(), String> {
        run_window(
            sora_appkit::installer::Installer::new(),
            Caps { fs: true, proc: true, ipc: true, settings: true, ..Caps::default() },
        )
    }
}

sora_sdk::export_app!(InstallerApp);
