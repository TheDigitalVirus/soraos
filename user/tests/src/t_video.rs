//! Films: their pictures at the time of their sound, pauses, places, and what is no film.
//! `cargo xtask test` attaches a sound device that nobody hears; without one a film goes by the
//! computer's clock. What gets to the screen is checked by `cargo xtask e2e --only video`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_film::{Film, Shown};
use sora_media::{Picture, Player, Why};
use sora_rt::abi::signals;
use sora_rt::audio::{self, UNITY};
use sora_rt::handle::{AsHandle, wait_item, wait_many};
use sora_rt::time::{Duration, Instant, sleep};
use sora_rt::{Error, fs, println};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "video::in_time",
        f: in_time,
    },
    Test {
        name: "video::pauses_and_places",
        f: pauses_and_places,
    },
    Test {
        name: "video::goes_on_without_its_sound",
        f: goes_on_without_its_sound,
    },
    Test {
        name: "video::refusals",
        f: refusals,
    },
];

/// 25 pictures a second: two seconds without sound, and one with it.
const GROUPS: &[u8] = include_bytes!("../../../libs/film/tests/fixtures/groups.mp4");
const WITH_SOUND: &[u8] = include_bytes!("../../../libs/film/tests/fixtures/with-sound.mp4");
const SOUND: &[u8] = include_bytes!("../../../libs/audio/tests/sounds/aac.m4a");
/// Six seconds of both.
const LONG: &[u8] = include_bytes!("../../../xtask/fixtures/film.mp4");
const EACH: Duration = Duration::from_millis(40);
/// The most sound that a device has taken and not played yet: four periods of 10 ms.
const HELD: Duration = Duration::from_millis(40);

fn file(name: &str, bytes: &[u8]) -> String {
    let path = alloc::format!("/data/video-{name}");
    fs::write(&path, bytes).expect("write");
    path
}

/// All pictures of a film, by which the player's are known.
fn pictures(film: &[u8]) -> Vec<Shown> {
    let mut film = Film::open(film).expect("open");
    core::iter::from_fn(|| film.next(0).expect("next")).collect()
}

/// Which one it is.
fn number(all: &[Shown], p: &Picture) -> usize {
    let same = |a: &Picture| (0..3).all(|i| a.plane(i).0 == p.plane(i).0);
    let found = all.iter().position(|s| same(&s.picture));
    found.expect("a picture that is not in the film")
}

/// Waits for the next picture, at most so long, and gives the sound what it needs meanwhile.
fn next(p: &mut Player, most: Duration) -> Option<alloc::sync::Arc<Picture>> {
    let end = Instant::now() + most;
    loop {
        let more = p.pump().expect("pump");
        if let Some(found) = p.picture() {
            return Some(found);
        }
        if Instant::now() >= end || p.finished() {
            return None;
        }
        p.wait();
        let video = p.video().expect("a video").as_handle();
        let mut items = Vec::from([wait_item(video, signals::SIGNALED)]);
        if let Some(sound) = p.sound().filter(|_| more) {
            items.push(wait_item(sound.as_handle(), signals::WRITABLE));
        }
        let _ = wait_many(&mut items, Some(end.min(Instant::now() + 2 * EACH)));
    }
}

/// Every picture comes at its time and not before, and the end when all was seen and heard.
fn in_time() {
    let device = audio::device().is_ok();
    for (name, bytes, sound) in [
        ("groups.mp4", GROUPS, false),
        ("sound.mp4", WITH_SOUND, true),
    ] {
        let (path, all) = (file(name, bytes), pictures(bytes));
        let mut p = Player::open(&path).expect("open");
        check_eq!(p.video().map(|v| v.size()), Some([64, 48]));
        check_eq!(
            (p.sound().is_some(), p.missing().is_some()),
            (sound && device, sound && !device)
        );
        let length = p.length().expect("its length");
        check!(
            length.abs_diff(EACH * all.len() as u32) < EACH,
            "{length:?}"
        );
        p.set_volume(UNITY / 64).expect("volume");
        let (t0, mut last, mut seen, mut late) = (Instant::now(), None, 0, Duration::ZERO);
        while !p.finished() {
            check!(
                t0.elapsed() < length + Duration::from_secs(10),
                "{name} has no end"
            );
            let Some(found) = next(&mut p, EACH * 4) else {
                continue;
            };
            let at = p.position();
            let n = number(&all, &found);
            check!(last.is_none_or(|l| l < n), "{name}: {n} after {last:?}");
            let due = EACH * n as u32;
            check!(at >= due, "{name}: picture {n} at {at:?}");
            (last, seen, late) = (Some(n), seen + 1, late.max(at - due));
        }
        let took = t0.elapsed();
        println!(
            "  ({name}: {seen} of {} pictures, {} ms late at most)",
            all.len(),
            late.as_millis()
        );
        check!(
            last == Some(all.len() - 1) && seen * 2 > all.len(),
            "{name}: {seen}, {last:?}"
        );
        check!(
            took + EACH > length && took < length + Duration::from_secs(2),
            "{name}: {took:?}"
        );
        check_eq!(p.position(), length, "{name}");
    }
}

fn pauses_and_places() {
    for (name, bytes) in [("groups.mp4", GROUPS), ("sound.mp4", WITH_SOUND)] {
        let (path, all) = (file(name, bytes), pictures(bytes));
        let mut p = Player::open(&path).expect("open");
        p.set_volume(UNITY / 64).expect("volume");
        let soon = Duration::from_secs(5);
        let get = |p: &mut Player| next(p, soon).map(|f| number(&all, &f));
        check!(get(&mut p).is_some(), "{name}: no first picture");
        p.pause(true).expect("pause");
        // What the device holds is still heard, and nothing after it; without sound nothing goes on.
        let paused = p.position();
        let most = p.sound().map_or(Duration::ZERO, |_| HELD);
        // Waiting for only as long as that lasts would be a race with its end.
        while next(&mut p, HELD * 5).is_some() {}
        let at = p.position();
        check!(
            at >= paused && at - paused <= most,
            "{name}: paused at {paused:?}, went on to {at:?}"
        );
        // Then nothing, and nobody is woken.
        check_eq!(
            next(&mut p, EACH * 5).map(|f| number(&all, &f)),
            None,
            "{name}"
        );
        check_eq!(p.position(), at, "{name} goes on");
        let video = p.video().expect("a video").as_handle();
        let told = video.wait(signals::SIGNALED, Some(Instant::now() + EACH));
        check_eq!(told.err(), Some(Error::TIMED_OUT));
        // The picture of a place is there while it stands still.
        let end = all.len() - 1;
        for n in [end, 0, 13, 12, end / 2] {
            p.seek(EACH * n as u32 + EACH / 2).expect("seek");
            check_eq!(get(&mut p), Some(n), "{name}");
            check!(
                p.position() < EACH * (n as u32 + 1),
                "{name}: {:?}",
                p.position()
            );
        }
        p.seek(Duration::from_secs(1000)).expect("seek");
        check_eq!(
            (get(&mut p), p.position()),
            (Some(end), p.length().expect("length"))
        );
        // On from the start; and it can be left in the middle, wherever its thread is.
        p.seek(Duration::ZERO).expect("seek");
        p.pause(false).expect("go on");
        // The first may be over already where the machine is slow.
        let first = get(&mut p).expect("a picture");
        check!(first < 4, "{name}: {first}");
        check!(
            get(&mut p).is_some_and(|n| n > first),
            "{name} does not go on"
        );
        for wait in [0, 3, 30] {
            let mut p = Player::open(&path).expect("open");
            p.seek(EACH * (end / 2) as u32).expect("seek");
            sleep(Duration::from_millis(wait));
            let t0 = Instant::now();
            drop(p);
            check!(
                t0.elapsed() < Duration::from_secs(2),
                "{:?} to leave it",
                t0.elapsed()
            );
        }
    }
}

/// Sound that is damaged from some place on ends there, and the film goes on by the computer's
/// clock.
fn goes_on_without_its_sound() {
    if audio::device().is_err() {
        return;
    }
    let mut film = LONG.to_vec();
    // The sizes of the sound's frames, from the fortieth on; its track is the second.
    let table = film.windows(4).rposition(|w| w == b"stsz").expect("stsz") + 16;
    let count = u32::from_be_bytes(film[table - 4..table].try_into().expect("4 bytes"));
    for size in 40..count as usize {
        film[table + 4 * size] = 0xff;
    }
    let mut p = Player::open(&file("damaged.mp4", &film)).expect("open");
    check!(p.sound().is_some() && p.missing().is_none());
    p.set_volume(UNITY / 64).expect("volume");
    let t0 = Instant::now();
    let why = loop {
        check!(
            t0.elapsed() < Duration::from_secs(10),
            "the sound has no end"
        );
        match p.pump() {
            Ok(_) => sleep(EACH),
            Err(why) => break why,
        }
    };
    check!(matches!(why, Why::Format(_)), "{why:?}");
    check_eq!((p.sound().is_some(), p.missing()), (false, Some(why)));
    check_eq!(p.length().map(|l| l.as_secs()), Some(6));
    let at = p.position();
    check!(at > Duration::from_secs(1), "{at:?}");
    let _ = next(&mut p, EACH);
    check!(next(&mut p, EACH * 5).is_some(), "no picture after {at:?}");
    p.seek(Duration::from_millis(5500)).expect("seek");
    while !p.finished() {
        let _ = next(&mut p, EACH * 4);
        check!(t0.elapsed() < Duration::from_secs(20), "it has no end");
    }
    check_eq!(Some(p.position()), p.length());
}

fn refusals() {
    let why = |name: &str, bytes: &[u8]| match Player::open(&file(name, bytes)) {
        Ok(_) => String::from("it opened"),
        Err(why) => alloc::format!("{why}"),
    };
    let text = why(
        "note.mp4",
        b"This is a text, whatever it is called, and it is long enough.",
    );
    check!(text.contains("not a file of sound or video"), "{text}");
    check!(why("empty.mp4", b"") != "it opened");
    check_eq!(
        Player::open("/data/none.mp4").err(),
        Some(Why::File(Error::NOT_FOUND))
    );
    // It ends in the middle of its table.
    let text = why("cut.mp4", &WITH_SOUND[..1000]);
    check!(text != "it opened", "{text}");
    // Only sound is no error, if there is something to hear it with.
    match (Player::open(&file("sound.m4a", SOUND)), audio::device()) {
        (Ok(p), Ok(_)) => check!(p.video().is_none() && p.missing().is_none()),
        (Err(why), Err(_)) => check_eq!(why, Why::Device(Error::NOT_FOUND)),
        (p, d) => check!(false, "{:?}, {:?}", p.err(), d.err()),
    }
    // A film that ends too soon is played as far as it goes.
    let mut p = Player::open(&file("short.mp4", &GROUPS[..GROUPS.len() * 2 / 3])).expect("open");
    let mut seen = 0;
    let t0 = Instant::now();
    while !p.finished() {
        seen += usize::from(next(&mut p, EACH * 4).is_some());
        check!(t0.elapsed() < Duration::from_secs(10), "it has no end");
    }
    check!((5..50).contains(&seen), "{seen}");
}
