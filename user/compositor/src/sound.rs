//! The machine's volume, for every program that plays something. Whether there is a sound device
//! is asked in a thread: right after boot its driver may still be looking for what is plugged in.

use sora_rt::audio::{self, Device};
use sora_rt::thread::{self, JoinHandle};
use sora_rt::{Handle, println};

#[derive(Default)]
pub struct Sound {
    looking: Option<JoinHandle<Option<Device>>>,
    refused: bool,
}

impl Sound {
    /// Starts looking for the device.
    pub fn look() -> Sound {
        let looking = thread::Builder::new().spawn(|| audio::device().ok());
        if let Err(e) = &looking {
            println!("compositor: warning: sound: no thread to look for a device with: {e:?}");
        }
        Sound {
            looking: looking.ok(),
            refused: false,
        }
    }

    /// The thread, to wait for (`TERMINATED`).
    pub fn handle(&self) -> Option<&JoinHandle<Option<Device>>> {
        self.looking.as_ref()
    }

    /// Whether the thread, which ended, found one.
    pub fn found(&mut self) -> bool {
        let device = self.looking.take().and_then(|j| j.join().ok()).flatten();
        match &device {
            Some(d) => println!("compositor: sound: {}", d.name()),
            None => println!("compositor: sound: no device"),
        }
        device.is_some()
    }

    /// Makes every program as loud as `volume` (0 to 100) says, or silent.
    pub fn set(&mut self, root: Option<&Handle>, volume: u8, muted: bool) {
        let gain = if muted { 0 } else { audio::gain(volume) };
        let done = root.map(|r| audio::set_master(r, gain));
        if !matches!(done, Some(Ok(()))) && !self.refused {
            println!("compositor: warning: sound: the volume cannot be set");
            self.refused = true;
        }
    }
}
