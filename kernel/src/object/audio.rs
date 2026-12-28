//! The `AudioStream` kernel object: a program's handle to its stream of sound
//! (`drivers::audio`). `WRITABLE` is asserted by the mixer, from the sound device's interrupt,
//! when it is time to write more. Dropping the last handle ends the sound.

use alloc::sync::Arc;

use sora_abi::{obj, rights};

use super::{KResult, KernelObject, SignalState, new_koid};
use crate::drivers::audio::Stream;

/// Rights of the handle `AUDIO_OPEN` returns.
pub const RIGHTS: u32 = rights::BASIC | rights::READ | rights::WRITE;

pub struct AudioStream {
    koid: u64,
    pub stream: Arc<Stream>,
}

impl AudioStream {
    pub fn open(pid: u64) -> KResult<Arc<Self>> {
        Ok(Arc::new(Self {
            koid: new_koid(),
            stream: Stream::open(pid)?,
        }))
    }
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        self.stream.close();
    }
}

impl KernelObject for AudioStream {
    fn obj_type(&self) -> u32 {
        obj::AUDIO
    }
    fn koid(&self) -> u64 {
        self.koid
    }
    fn signals(&self) -> Option<&SignalState> {
        Some(&self.stream.signals)
    }
}
