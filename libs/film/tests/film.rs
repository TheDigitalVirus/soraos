//! Two small files made by ffmpeg (`testsrc2`, 25 pictures in a second): one that can be started
//! from every twelfth picture, one only from its first, and with sound.

use sora_film::{Error, Film, Shown};

fn data(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}.mp4", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).unwrap()
}

fn all(film: &mut Film<&[u8]>) -> Vec<Shown> {
    std::iter::from_fn(|| film.next(0).unwrap()).collect()
}

fn same(a: &Shown, b: &Shown) -> bool {
    let planes = |s: &Shown, i: usize| {
        let (data, stride, [w, h]) = s.picture.plane(i);
        let rows = data.chunks(stride).take(h).flat_map(|r| r[..w].to_vec());
        rows.collect::<Vec<u8>>()
    };
    a.at == b.at && (0..3).all(|i| planes(a, i) == planes(b, i))
}

#[test]
fn in_order_and_in_time() {
    for (name, n) in [("groups", 50), ("with-sound", 25)] {
        let data = data(name);
        let mut film = Film::open(&data[..]).unwrap();
        assert_eq!(
            (film.size(), film.length()),
            ([64, 48], n * 40_000),
            "{name}"
        );
        let all = all(&mut film);
        let times: Vec<i64> = all.iter().map(|s| s.at).collect();
        assert_eq!(
            times,
            (0..n).map(|i| i * 40_000).collect::<Vec<_>>(),
            "{name}"
        );
        // Each is another picture.
        assert!(all.windows(2).all(|w| !same(
            &w[0],
            &Shown {
                at: w[0].at,
                ..w[1].clone()
            }
        )));
        assert_eq!(film.left_out(), 0);
        assert!(film.next(0).unwrap().is_none());
    }
}

#[test]
fn goes_to_any_place() {
    for name in ["groups", "with-sound"] {
        let data = data(name);
        let mut film = Film::open(&data[..]).unwrap();
        let all = all(&mut film);
        let n = all.len() as i64;
        for i in [n - 1, 0, 13, 12, 11, 1, n / 2, 23, 24] {
            for within in [0, 1, 39_999] {
                film.seek(i * 40_000 + within);
                let now = i * 40_000;
                for want in all.iter().skip(i as usize).take(4) {
                    let got = film.next(now).unwrap().unwrap();
                    assert!(
                        same(&got, want),
                        "{name} {i} {within}: {} {}",
                        got.at,
                        want.at
                    );
                }
            }
        }
        // Before the start, and after the end.
        film.seek(-5_000_000);
        assert_eq!(film.next(0).unwrap().unwrap().at, 0);
        film.seek(500_000_000);
        assert_eq!(film.next(0).unwrap().unwrap().at, (n - 1) * 40_000);
        assert!(film.next(0).unwrap().is_none());
    }
}

/// When it is slower than the clock it leaves out what no other picture needs, then whole groups;
/// and what it still shows is right.
#[test]
fn leaves_out_what_comes_too_late() {
    let data = data("groups");
    let mut film = Film::open(&data[..]).unwrap();
    let all = all(&mut film);
    for step in [80_000, 200_000, 700_000] {
        film.seek(0);
        let before = film.left_out();
        let (mut now, mut shown) = (0, 0);
        while let Some(s) = film.next(now).unwrap() {
            let want = all.iter().find(|w| w.at == s.at).unwrap();
            assert!(same(&s, want), "{step}: {}", s.at);
            shown += 1;
            now += step;
        }
        let left_out = film.left_out() - before;
        assert_eq!(shown + left_out, all.len() as u64, "{step}");
        assert!(left_out > 5, "{step}: {left_out}");
        // It keeps up: no more than a few pictures for each group that is passed over.
        assert!(shown < 45, "{step}: {shown}");
    }
}

/// A file that ends too soon, or has errors, is played as far as it goes.
#[test]
fn damaged_files() {
    let good = data("groups");
    for len in [good.len() * 2 / 3, good.len() - 1] {
        let mut film = Film::open(&good[..len]).unwrap();
        let n = all(&mut film).len();
        assert!((10..50).contains(&n), "{n}");
    }
    let mut any = 0;
    for i in 0..400u64 {
        let mut bad = good.clone();
        let at = (i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 33) as usize % bad.len();
        bad[at] ^= 1 << (i % 8);
        let Ok(mut film) = Film::open(&bad[..]) else {
            continue;
        };
        for _ in 0..200 {
            match film.next(0) {
                Ok(Some(_)) => any += 1,
                _ => break,
            }
        }
        film.seek(1_000_000);
        let _ = film.next(1_000_000);
    }
    assert!(any > 5000, "{any}");
}

#[test]
fn no_film() {
    assert!(matches!(
        Film::open(&b"no film at all, only text"[..]),
        Err(Error::File(_))
    ));
    // The same file, but it says its video is of another kind.
    let mut other = data("groups");
    let at = other.windows(4).rposition(|w| w == b"avc1").unwrap();
    other[at..at + 4].copy_from_slice(b"hvc1");
    let e = Film::open(&other[..]).err().unwrap();
    assert_eq!(e.to_string(), "H.265 video cannot be played");
}
