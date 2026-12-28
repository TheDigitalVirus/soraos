//! Sound syscalls (`sora_abi::sys::AUDIO_OPEN..=AUDIO_MASTER`).

use alloc::vec;
use core::mem::size_of;

use sora_abi::audio::{self as abi, op};
use sora_abi::{rights, sys};

use super::SysResult;
use crate::drivers::audio;
use crate::object::audio::{AudioStream, RIGHTS};
use crate::object::{Error, KResult, Resource};
use crate::proc;
use crate::proc::usercopy::{Pod, check_range, copy_from_user, slice_bytes_mut, write_user};

/// Frames copied from the program at a time.
const CHUNK: usize = 1024;

pub fn call(nr: u64, a: &[u64; 6]) -> SysResult {
    match nr {
        sys::AUDIO_OPEN => open(),
        sys::AUDIO_WRITE => write(hv(a[0])?, a[1], a[2]),
        sys::AUDIO_CONTROL => control(hv(a[0])?, a[1], a[2]),
        sys::AUDIO_INFO => {
            let s = stream(hv(a[0])?, rights::READ)?;
            give(a[1], a[2], || Ok(s.stream.info()))
        }
        sys::AUDIO_DEVICE => give(a[0], a[1], || {
            audio::device()
                .map(|d| d.describe())
                .ok_or(Error::NOT_FOUND)
        }),
        sys::AUDIO_MASTER => master(hv(a[0])?, a[1]),
        _ => Err(Error::NOSYS),
    }
}

fn hv(v: u64) -> KResult<u32> {
    u32::try_from(v).map_err(|_| Error::BAD_HANDLE)
}

fn stream(h: u32, r: u32) -> KResult<alloc::sync::Arc<AudioStream>> {
    proc::current().get::<AudioStream>(h, r)
}

/// Writes a struct to the program's buffer.
fn give<T: Pod>(buf: u64, len: u64, v: impl FnOnce() -> KResult<T>) -> SysResult {
    if (len as usize) < size_of::<T>() {
        return Err(Error::BUFFER_TOO_SMALL);
    }
    check_range(buf as usize, size_of::<T>())?;
    write_user(buf as usize, &v()?)?;
    Ok(size_of::<T>() as u64)
}

fn open() -> SysResult {
    let p = proc::current();
    if !p.with_handles(|t| t.has_room(1)) {
        return Err(Error::LIMIT);
    }
    let s = AudioStream::open(p.pid())?;
    p.add_handle(s, RIGHTS).map(u64::from)
}

fn write(h: u32, buf: u64, len: u64) -> SysResult {
    let s = stream(h, rights::WRITE)?;
    let (buf, len) = (buf as usize, len as usize);
    if !len.is_multiple_of(abi::FRAME) {
        return Err(Error::INVALID);
    }
    check_range(buf, len)?;
    if len == 0 {
        return Ok(0);
    }
    let frames = (len / abi::FRAME).min(s.stream.room());
    if frames == 0 {
        return Err(Error::SHOULD_WAIT);
    }
    let mut tmp = vec![[0i16; 2]; frames.min(CHUNK)];
    let mut done = 0;
    while done < frames {
        let part = &mut tmp[..(frames - done).min(CHUNK)];
        copy_from_user(slice_bytes_mut(part), buf + done * abi::FRAME)?;
        let n = s.stream.write(part);
        done += n;
        if n < part.len() {
            // Another thread writes to it too.
            break;
        }
    }
    s.stream.go()?;
    Ok((done * abi::FRAME) as u64)
}

fn control(h: u32, what: u64, value: u64) -> SysResult {
    let s = &stream(h, rights::WRITE)?.stream;
    match what {
        op::PLAY => s.play(true)?,
        op::PAUSE => s.play(false)?,
        op::CLEAR => s.clear(),
        op::VOLUME if value <= abi::UNITY as u64 => s.set_volume(value as u32),
        op::WAKE if value <= abi::QUEUE_FRAMES as u64 => s.set_wake(value as usize),
        _ => return Err(Error::INVALID),
    }
    Ok(0)
}

fn master(h: u32, volume: u64) -> SysResult {
    proc::current().get::<Resource>(h, rights::MANAGE)?;
    if volume > abi::UNITY as u64 {
        return Err(Error::INVALID);
    }
    audio::set_master(volume as u32);
    Ok(0)
}
