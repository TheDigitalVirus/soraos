//! The sidebar: favourite folders in the home folder and the locations (volumes) of the
//! system, plus the home folder layout created on first use.

use alloc::string::String;
use alloc::vec::Vec;

use files_core::path::join;
use sora_rt::fs;
use sora_ui::{Icon, ListModel, Row, Tone};

/// Where the user's files live (on the persistent disk).
pub fn home() -> String {
    sora_rt::env::home_folder()
}

/// Folders created in a new home folder (and shown as favourites).
pub const STANDARD: [(&str, Icon); 4] = [
    ("Documents", Icon::FileText),
    ("Downloads", Icon::Download),
    ("Pictures", Icon::Image),
    ("Music", Icon::Volume),
];

/// Creates `/data/home` and its standard folders if the data disk is there and they are
/// missing. Returns whether the home folder exists afterwards.
pub fn ensure_home() -> bool {
    let home = home();
    let home = home.as_str();
    if fs::metadata(home).is_ok_and(|m| m.is_dir()) {
        return true;
    }
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir() && !m.read_only()) {
        return false;
    }
    if fs::create_dir_all(home).is_err() {
        return false;
    }
    for (name, _) in STANDARD {
        let _ = fs::create_dir(&join(home, name));
    }
    sora_rt::println!("files: created the home folder {}", home);
    true
}

pub struct Place {
    pub name: &'static str,
    pub icon: Icon,
    pub path: String,
    pub available: bool,
}

/// A sidebar section.
pub struct Places(pub Vec<Place>);

impl Places {
    pub fn favourites(home: bool) -> Places {
        let folder = self::home();
        let mut v = Vec::new();
        v.push(Place {
            name: "Home",
            icon: Icon::Home,
            path: folder.clone(),
            available: home,
        });
        for (name, icon) in STANDARD {
            v.push(Place {
                name,
                icon,
                path: join(&folder, name),
                available: home && fs::exists(&join(&folder, name)),
            });
        }
        Places(v)
    }

    /// `disks`: whether there are other disks to look at (which is done when they are opened).
    pub fn locations(data: bool, disks: bool) -> Places {
        Places(Vec::from([
            Place {
                name: "Data disk",
                icon: Icon::Memory,
                path: String::from("/data"),
                available: data,
            },
            Place {
                name: "System",
                icon: Icon::Cpu,
                path: String::from("/"),
                available: true,
            },
            Place {
                name: "Programs",
                icon: Icon::Terminal,
                path: String::from("/bin"),
                available: true,
            },
            Place {
                name: "Other disks",
                icon: Icon::Memory,
                path: String::from(fs::DISKS),
                available: disks,
            },
        ]))
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.0.iter().position(|p| p.path == path)
    }
}

impl ListModel for Places {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        let p = &self.0[index];
        let tone = if p.available { Tone::Normal } else { Tone::Dim };
        row.icon(p.icon, Tone::Dim).cell_tone(p.name, tone);
    }
}
