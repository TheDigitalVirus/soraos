//! Sound: streams, their clock, pauses and seeks, limits and refusals, and files played to their
//! end. `cargo xtask test` attaches a sound device that nobody hears and says so with `sound` on
//! the command line; what comes out of it is checked by `cargo xtask e2e --only sound`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_media::{Track, Why};
use sora_rt::abi::{audio as abi, obj, signals, sys as abi_sys};
use sora_rt::audio::{self, Frame, PLAYING, QUEUE_FRAMES, RATE, RUNNING, Stream, UNITY};
use sora_rt::handle::AsHandle;
use sora_rt::process::Command;
use sora_rt::session::capture;
use sora_rt::time::{Duration, Instant, sleep};
use sora_rt::{Error, Handle, fs, println, sys, sysinfo};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "audio::clock",
        f: clock,
    },
    Test {
        name: "audio::pause_seek_and_close",
        f: pause_seek_and_close,
    },
    Test {
        name: "audio::refusals",
        f: refusals,
    },
    Test {
        name: "audio::limits",
        f: limits_hold,
    },
    Test {
        name: "audio::files",
        f: files,
    },
];

/// Whether there is a sound device: a run that attaches one says so.
fn attached() -> bool {
    let line = sysinfo::cmdline().unwrap_or_default();
    let there = line.split_whitespace().any(|w| w == "sound");
    match audio::device() {
        Ok(d) => {
            println!("  ({}, outputs {:#x})", d.name(), d.outputs);
            check!(!d.name().is_empty() && d.outputs != 0);
        }
        Err(e) => {
            check_eq!(e, Error::NOT_FOUND);
            check!(!there, "no sound device was found");
            check_eq!(Stream::open().err(), Some(Error::NOT_FOUND));
            println!("  (no sound device: skipped)");
            return false;
        }
    }
    true
}

/// `n` frames of a quiet tone (nobody hears the tests, but someone may have loudspeakers on).
fn tone(n: usize) -> Vec<Frame> {
    let at = |i: usize| (sora_audio::sine(i as f64 * 440.0 / RATE as f64) * 300.0) as i16;
    (0..n).map(|i| [at(i), -at(i)]).collect()
}

fn soon(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        check!(Instant::now() < deadline, "{what} never happened");
        sleep(Duration::from_millis(2));
    }
}

fn millis(frames: u64) -> u64 {
    frames * 1000 / RATE as u64
}

/// What is heard goes on as time does, and says when everything was.
fn clock() {
    if !attached() {
        return;
    }
    let s = Stream::open().expect("open");
    let i = s.info().expect("info");
    check_eq!((i.heard, i.taken, i.queued, i.dry), (0, 0, 0, 0));
    check_eq!(i.flags & PLAYING, PLAYING);
    // More than fits: as much as fits is taken, at once.
    let sound = tone(QUEUE_FRAMES as usize + 5000);
    let t0 = Instant::now();
    let first = s.write(&sound).expect("write");
    check!(t0.elapsed() < Duration::from_millis(500), "a write waited");
    check!(
        first >= QUEUE_FRAMES as usize && first < sound.len(),
        "{first} frames"
    );
    let mut left = &sound[first..];
    // It is told when there is room: once half was taken.
    check_eq!(
        s.as_handle()
            .wait(signals::WRITABLE, Some(Instant::now()))
            .err(),
        Some(Error::TIMED_OUT)
    );
    while !left.is_empty() {
        s.wait(Some(Instant::now() + Duration::from_secs(5)))
            .expect("room");
        let i = s.info().expect("info");
        check!(i.queued <= QUEUE_FRAMES / 2, "{} wait", i.queued);
        left = &left[s.write(left).expect("write")..];
    }
    // The clock: never back, never ahead of what the device took, and as fast as time.
    let (a, mut last) = (s.info().expect("info"), 0);
    let end = Instant::now() + Duration::from_millis(150);
    while Instant::now() < end {
        let i = s.info().expect("info");
        check!(
            i.heard >= last && i.heard <= i.taken,
            "{} then {} of {}",
            last,
            i.heard,
            i.taken
        );
        check!(i.taken + i.queued as u64 == sound.len() as u64);
        last = i.heard;
        sleep(Duration::from_millis(1));
    }
    let b = s.info().expect("info");
    let (time, heard) = (
        (b.time_ns - a.time_ns) / 1_000_000,
        millis(b.heard - a.heard),
    );
    check!(
        heard.abs_diff(time) <= 60,
        "{heard} ms were heard in {time} ms"
    );
    s.finish().expect("finish");
    let i = s.info().expect("info");
    check_eq!(
        (i.heard, i.taken, i.queued),
        (sound.len() as u64, sound.len() as u64, 0)
    );
    let whole = t0.elapsed().as_millis() as u64;
    let least = millis(sound.len() as u64);
    // An emulated device catches up when it was late, and is a little ahead for a while.
    check!(
        (least - 40..least + 700).contains(&whole),
        "{least} ms of sound took {whole} ms"
    );
    // With nothing to play the device stops by itself.
    soon("the device's stop", || {
        s.info().expect("info").flags & RUNNING == 0
    });
    // And starts again.
    s.write(&tone(960)).expect("write");
    check_eq!(s.info().expect("info").flags & RUNNING, RUNNING);
    s.finish().expect("finish");
    check_eq!(s.info().expect("info").heard, sound.len() as u64 + 960);
}

fn pause_seek_and_close() {
    if !attached() {
        return;
    }
    let s = Stream::open().expect("open");
    s.pause().expect("pause");
    s.write(&tone(9600)).expect("write");
    sleep(Duration::from_millis(100));
    let i = s.info().expect("info");
    check_eq!((i.taken, i.queued, i.flags & PLAYING), (0, 9600, 0));
    s.play().expect("play");
    soon("the first frame", || s.info().expect("info").heard > 0);
    s.pause().expect("pause");
    let i = s.info().expect("info");
    check!(i.taken < 9600 && i.taken.is_multiple_of(480), "{}", i.taken);
    sleep(Duration::from_millis(100));
    let j = s.info().expect("info");
    check_eq!((j.taken, j.queued), (i.taken, i.queued));
    check_eq!(j.heard, j.taken, "what the device had is heard");
    // A seek forgets the rest.
    s.clear().expect("clear");
    check_eq!(s.info().expect("info").queued, 0);
    s.wait(Some(Instant::now())).expect("room after a clear");
    s.write(&tone(480)).expect("write");
    s.play().expect("play");
    s.finish().expect("finish");
    let i = s.info().expect("info");
    check_eq!((i.heard, i.dry), (j.taken + 480, 0));
    // How far ahead the program wants to write.
    s.pause().expect("pause");
    s.write(&tone(2000)).expect("write");
    s.wake_at(1999).expect("wake");
    check!(s.wait(Some(Instant::now())).is_err());
    s.wake_at(2000).expect("wake");
    s.wait(Some(Instant::now())).expect("room");
    // Many at once, each its own; one that goes away in the middle takes nothing along.
    let many: Vec<Stream> = (0..8).map(|_| Stream::open().expect("open")).collect();
    for (k, s) in many.iter().enumerate() {
        s.set_volume(UNITY / (k as u32 + 1)).expect("volume");
        check_eq!(s.write(&tone(4800)).expect("write"), 4800);
    }
    drop(s);
    for s in &many {
        s.finish().expect("finish");
        check_eq!(s.info().expect("info").heard, 4800);
    }
}

fn refusals() {
    if !attached() {
        return;
    }
    let s = Stream::open().expect("open");
    let h = s.as_handle();
    let info = h.info().expect("handle");
    check_eq!(info.obj_type, obj::AUDIO);
    let raw = s.raw();
    // Not whole frames, not the program's memory, nothing.
    let write = |at: usize, len: usize| match crate::raw(
        abi_sys::AUDIO_WRITE,
        [raw as u64, at as u64, len as u64, 0, 0, 0],
    ) {
        n if n < 0 => Err(Error(-n)),
        n => Ok(n as u64),
    };
    let buf = [0u8; 64];
    let at = buf.as_ptr() as usize;
    check_eq!(write(at, 6), Err(Error::INVALID));
    check_eq!(write(at, 0), Ok(0));
    check_eq!(write(0x10, 64), Err(Error::FAULT));
    check_eq!(write(usize::MAX - 3, 4), Err(Error::FAULT));
    check_eq!(s.info().expect("info").queued, 0);
    let control = |what: u64, value: u64| sys::audio_control(raw, what, value);
    check_eq!(control(99, 0), Err(Error::INVALID));
    check_eq!(
        control(abi::op::VOLUME, UNITY as u64 + 1),
        Err(Error::INVALID)
    );
    check_eq!(
        control(abi::op::WAKE, QUEUE_FRAMES as u64 + 1),
        Err(Error::INVALID)
    );
    // Other handles, and the machine's volume without the right to it.
    let (a, _b) = sora_rt::channel::Channel::create().expect("channel");
    check_eq!(
        sys::audio_control(a.raw(), abi::op::PLAY, 0),
        Err(Error::WRONG_TYPE)
    );
    check_eq!(sys::audio_master(raw, UNITY), Err(Error::WRONG_TYPE));
    check_eq!(sys::audio_master(u32::MAX, UNITY), Err(Error::BAD_HANDLE));
    // Read-only and write-only copies do half each.
    let narrow = |r: u32| -> Handle { h.duplicate(r).expect("duplicate") };
    let read = narrow(sora_rt::abi::rights::READ);
    check_eq!(
        sys::audio_control(read.raw(), abi::op::PLAY, 0),
        Err(Error::ACCESS)
    );
    let write = narrow(sora_rt::abi::rights::WRITE);
    let mut i = audio::Info::default();
    check_eq!(sys::audio_info(write.raw(), &mut i), Err(Error::ACCESS));
}

fn limits_hold() {
    if !attached() {
        return;
    }
    let mut all = Vec::new();
    let why = loop {
        match Stream::open() {
            Ok(s) => all.push(s),
            Err(e) => break e,
        }
        check!(all.len() <= abi::STREAMS_PER_PROCESS);
    };
    check_eq!((all.len(), why), (abi::STREAMS_PER_PROCESS, Error::LIMIT));
    drop(all);
    // The room is there again, also after streams that were playing.
    for _ in 0..3 {
        let all: Vec<Stream> = (0..abi::STREAMS_PER_PROCESS)
            .map(|k| {
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    match Stream::open() {
                        Ok(s) => return s,
                        Err(e) => {
                            check!(e == Error::LIMIT && Instant::now() < deadline, "{k}: {e:?}")
                        }
                    }
                    sleep(Duration::from_millis(5));
                }
            })
            .collect();
        for s in &all {
            check_eq!(s.write(&tone(100)).expect("write"), 100);
        }
    }
}

/// Files of every kind, from the program's own memory by way of a disk.
fn files() {
    let kinds: [(&str, &[u8], &str); 5] = [
        (
            "16.flac",
            include_bytes!("../../../libs/audio/tests/sounds/16.flac"),
            "FLAC",
        ),
        (
            "lame.mp3",
            include_bytes!("../../../libs/audio/tests/sounds/lame.mp3"),
            "MP3",
        ),
        (
            "two.mp2",
            include_bytes!("../../../libs/audio/tests/sounds/two.mp2"),
            "MP3",
        ),
        (
            "aac.m4a",
            include_bytes!("../../../libs/audio/tests/sounds/aac.m4a"),
            "AAC",
        ),
        (
            "aac.aac",
            include_bytes!("../../../libs/audio/tests/sounds/aac.aac"),
            "AAC",
        ),
    ];
    let there = attached();
    let path = |name: &str| alloc::format!("/data/sound-{name}");
    for (name, bytes, format) in kinds {
        let file = path(name);
        fs::write(&file, bytes).expect("write");
        let mut t = match Track::open(&file) {
            Ok(t) => t,
            Err(why) => {
                check!(
                    !there && why == Why::Device(Error::NOT_FOUND),
                    "{name}: {why}"
                );
                continue;
            }
        };
        check_eq!(
            (t.sound().format, t.sound().rate, t.sound().channels),
            (format, 44100, 2)
        );
        check_eq!(
            t.length().is_some(),
            !["two.mp2", "aac.aac"].contains(&name),
            "{name}"
        );
        t.set_volume(UNITY / 64).expect("volume");
        let t0 = Instant::now();
        while t.pump().expect("pump") {
            t.wait(Some(t0 + Duration::from_secs(5)));
        }
        soon("the end", || t.finished());
        let (took, at) = (t0.elapsed(), t.position());
        // A quarter of a second, and what an encoder adds.
        check!(
            (240..400).contains(&at.as_millis()),
            "{name}: ends at {at:?}"
        );
        check!(
            took >= at && took < at + Duration::from_millis(700),
            "{name}: {at:?} took {took:?}"
        );
        // To a place in the middle, and to the end.
        t.seek(Duration::from_millis(200)).expect("seek");
        check_eq!(t.position(), Duration::from_millis(200));
        while t.pump().expect("pump") {
            t.wait(None);
        }
        soon("the end", || t.finished());
        check!(
            t.position().abs_diff(at) < Duration::from_millis(3),
            "{name}: {:?}",
            t.position()
        );
        t.seek(Duration::from_secs(1000)).expect("seek");
        while t.pump().expect("pump") {}
        soon("the end", || t.finished());
    }
    // What is no sound, damaged or not there.
    let bad = path("bad");
    for (bytes, what) in [
        (
            &b"This is a text, not a sound, and long enough for a header."[..],
            "not a file of sound",
        ),
        (&b"RIFF"[..], "damaged"),
        (&kinds[0].1[..60], "damaged"),
    ] {
        fs::write(&bad, bytes).expect("write");
        let why = Track::open(&bad).err().expect("it opened");
        let text = alloc::format!("{why}");
        check!(text.contains(what), "{text}");
    }
    check_eq!(
        Track::open(&path("none")).err(),
        Some(Why::File(Error::NOT_FOUND))
    );
    // The program.
    let play = |args: &[&str]| {
        let deadline = Instant::now() + Duration::from_secs(20);
        let cmd = args.iter().fold(Command::new("/bin/play"), |c, a| c.arg(a));
        let r = capture(cmd, b"", 4096, Some(deadline)).expect("run /bin/play");
        (r.code, String::from_utf8_lossy(&r.output).into_owned())
    };
    if there {
        let (code, text) = play(&["-v", "1", &path("lame.mp3")]);
        check_eq!(code, 0);
        check!(
            text.contains("sound-lame.mp3: MP3, 44100 Hz, stereo, 0:00"),
            "{text}"
        );
        let (code, text) = play(&["-q", &bad, &path("none")]);
        check_eq!(code, 1);
        check!(
            text.contains("damaged") && text.contains("NOT_FOUND"),
            "{text}"
        );
    } else {
        let (code, text) = play(&[&path("lame.mp3"), &path("two.mp2")]);
        check_eq!(code, 1);
        check_eq!(text.matches("no sound device").count(), 1);
    }
    check_eq!(play(&[]).0, 2);
    check_eq!(play(&["-v", "101", "x"]).0, 2);
    for name in kinds.iter().map(|k| k.0).chain(["bad"]) {
        fs::remove_file(&path(name)).expect("remove");
    }
}
