//! Wallpapers, made off the frame loop: one thread draws a built-in one or reads and scales a
//! picture ([`sora_wallpaper`]) while the loop goes on drawing; the loop waits on the thread's
//! handle and gives the result to the engine. A request made while one is being made waits for
//! it, and only the last one is kept. Also the slideshow's choice of the next one.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_gfx::{Size, Surface};
use sora_rt::abi::signals;
use sora_rt::handle::AsHandle;
use sora_rt::thread::{self, JoinHandle};
use sora_rt::time::{Duration, Instant};
use sora_rt::{fs, println, sysinfo};

/// Shown through a picture's transparent parts (the default wallpaper's darkest colour).
const GROUND: u32 = 0xff07_0b1c;

/// A finished wallpaper.
pub struct Done {
    pub name: String,
    pub size: Size,
    pub dark: bool,
    pub made: Result<Surface<'static>, String>,
    /// Time taken, and the file's size (0: drawn).
    pub ms: u64,
    pub bytes: u64,
}

#[derive(Default)]
pub struct Loader {
    job: Option<JoinHandle<Done>>,
    wanted: Option<(String, Size, bool)>,
    /// Pictures that could not be read: the slideshow goes past them.
    bad: Vec<String>,
}

fn make(name: String, size: Size, dark: bool) -> Done {
    let t0 = Instant::now();
    let mut bytes = 0;
    let made = if sora_proto::wallpaper_picture(&name).is_some() {
        picture(&name, size, &mut bytes)
    } else {
        Ok(sora_wallpaper::builtin(&name, size, dark))
    };
    Done {
        name,
        size,
        dark,
        made,
        ms: t0.elapsed().as_millis() as u64,
        bytes,
    }
}

fn picture(path: &str, size: Size, bytes: &mut u64) -> Result<Surface<'static>, String> {
    let why = |e: sora_rt::Error| format!("{e:?}");
    // A picture too large for this machine is refused: running out of memory here would take
    // the desktop down, again at every start.
    let room = sysinfo::system().map_or(64 << 20, |s| s.free_ram / 4);
    *bytes = fs::metadata(path).map_err(why)?.len();
    if *bytes > sora_wallpaper::MAX_FILE.min(room) {
        return Err(format!("{} MiB, too large", *bytes >> 20));
    }
    let data = fs::read(path).map_err(why)?;
    sora_wallpaper::picture(&data, size, GROUND, room).map_err(|e| e.to_string())
}

impl Loader {
    /// Makes wallpaper `name` for a `size` screen, after the one being made, if any. Returns
    /// the result at once only if no thread could be started (then it was made here).
    #[must_use]
    pub fn request(&mut self, name: String, size: Size, dark: bool) -> Option<Done> {
        if self.job.is_some() {
            self.wanted = Some((name, size, dark));
            return None;
        }
        let n = name.clone();
        match thread::Builder::new().spawn(move || make(n, size, dark)) {
            Ok(j) => {
                self.job = Some(j);
                None
            }
            Err(e) => {
                println!(
                    "compositor: wallpaper: no thread ({:?}), made in the frame loop",
                    e
                );
                Some(make(name, size, dark))
            }
        }
    }

    /// The running thread, to wait for (`TERMINATED`).
    pub fn handle(&self) -> Option<&JoinHandle<Done>> {
        self.job.as_ref()
    }

    /// Waits up to `limit` for the wallpaper being made: true if it is done.
    pub fn wait(&self, limit: Duration) -> bool {
        self.job.as_ref().is_some_and(|j| {
            j.as_handle()
                .wait(signals::TERMINATED, Some(Instant::after(limit)))
                .is_ok()
        })
    }

    /// The finished one, once its thread ended; the request that waited starts, and its result
    /// comes second if it had to be made here (see [`Loader::request`]).
    pub fn take_done(&mut self) -> [Option<Done>; 2] {
        let Some(j) = self.job.take() else {
            return [None, None];
        };
        let done = j.join().ok();
        let next = self
            .wanted
            .take()
            .and_then(|(n, s, d)| self.request(n, s, d));
        for d in [&done, &next].into_iter().flatten() {
            self.bad.retain(|b| *b != d.name);
            if d.made.is_err() {
                self.bad.push(d.name.clone());
            }
        }
        [done, next]
    }

    /// The slideshow's wallpaper after `current`: the pictures in the wallpaper folder by name,
    /// round, without those that could not be read; with none, the built-in ones. `None` if
    /// there is no other.
    pub fn next_after(&self, current: &str) -> Option<String> {
        let dir = sora_proto::WALLPAPER_DIR;
        let mut names = Vec::new();
        for e in fs::read_dir(dir).into_iter().flatten() {
            match e {
                Ok(e) if e.is_file() => names.push(format!("{dir}/{}", e.name)),
                Ok(_) => {}
                Err(e) => println!("compositor: warning: {dir}: some of it is missing: {e:?}"),
            }
        }
        names.retain(|n| {
            sora_proto::wallpaper_picture(n).is_some() && (n == current || !self.bad.contains(n))
        });
        if names.iter().all(|n| self.bad.contains(n)) {
            names = sora_proto::BUILTIN_WALLPAPERS
                .iter()
                .map(|s| s.to_string())
                .collect();
        } else {
            names.sort_by(|a, b| sora_wallpaper::by_name(a, b));
        }
        // One that is gone from the folder still has its place in the order.
        let after = |n: &String| sora_wallpaper::by_name(n, current).is_gt();
        let next = match names.iter().position(|n| n == current) {
            Some(i) => (i + 1) % names.len(),
            None => names.iter().position(after).unwrap_or(0),
        };
        let next = names.swap_remove(next);
        (next != current).then_some(next)
    }
}
