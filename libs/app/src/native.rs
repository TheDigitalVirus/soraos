//! Parte que depende do `sora-rt` completo (feature `native`; não compila no Core ainda).

#[path = "conn.rs"]
pub mod conn;
mod context;
pub mod dialogs;
mod run;

pub use conn::{Connection, Window, WindowOptions};
pub use context::{Context, MAX_WATCHES, SourceId};
pub use run::{EXIT_DISCONNECTED, run};
pub use sora_proto::{Event, Request, Resolution, Setting, Settings, WindowKind, WindowStates};

use sora_rt::sync::Once;
use sora_rt::{Error, Result};
use sora_ui::{Font, Fonts, Theme};

/// Maps and parses a font file once for the life of the process (zero-copy from the system
/// image). For extra fonts beyond [`fonts`] (e.g. `/fonts/SourceCodePro-Bold.ttf`).
pub fn load_font(path: &str) -> Result<&'static Font<'static>> {
    let bytes = sora_rt::fs::map_static(path)?;
    sora_ui::leak_font(bytes).ok_or(Error::DECODE)
}

static FONTS: Once<Option<Fonts>> = Once::new();

/// The desktop fonts (Lato Regular / Light, Source Code Pro), loaded on first use and shared
/// by every window of the process.
pub fn fonts() -> Result<Fonts> {
    let f = FONTS.get_or_init(|| {
        Some(Fonts {
            ui: load_font("/fonts/Lato-Regular.ttf").ok()?,
            light: load_font("/fonts/Lato-Light.ttf").ok()?,
            mono: load_font("/fonts/SourceCodePro-Regular.ttf").ok()?,
        })
    });
    f.ok_or(Error::NOT_FOUND)
}

/// The desktop's light or dark toolkit theme.
pub fn theme(fonts: Fonts, dark: bool) -> Theme {
    if dark {
        Theme::dark(fonts)
    } else {
        Theme::light(fonts)
    }
}
