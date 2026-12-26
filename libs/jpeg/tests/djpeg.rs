//! Interop (ignored: needs `djpeg`, the reference decoder): every JPEG file in the folder named
//! by `JPEGS` decoded here and by it; every pixel must agree.
//! `JPEGS=/dir cargo test -p sora-jpeg --release -- --ignored`.

use std::process::Command;

/// The reference decoder's picture: width, height, `0xFFRRGGBB`.
fn reference(path: &std::path::Path) -> Option<(u32, u32, Vec<u32>)> {
    let o = Command::new("djpeg")
        .args(["-dct", "int", "-rgb", "-ppm"])
        .arg(path)
        .output()
        .expect("djpeg");
    if !o.status.success() {
        return None;
    }
    let b = o.stdout;
    let mut at = 0;
    let mut word = || {
        while b[at].is_ascii_whitespace() {
            at += 1;
        }
        let s = at;
        while !b[at].is_ascii_whitespace() {
            at += 1;
        }
        String::from_utf8(b[s..at].to_vec()).unwrap()
    };
    assert_eq!(word(), "P6");
    let (w, h): (u32, u32) = (word().parse().unwrap(), word().parse().unwrap());
    assert_eq!(word(), "255");
    let px = b[at + 1..].as_chunks::<3>().0.iter();
    Some((
        w,
        h,
        px.map(|p| 0xff00_0000 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32)
            .collect(),
    ))
}

#[test]
#[ignore]
fn the_reference_decoder_sees_the_same_pixels() {
    let dir = std::env::var("JPEGS").expect("JPEGS=folder");
    let (mut n, mut skipped, mut bad) = (0, 0, 0);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg" || e == "jpeg"))
        .collect();
    files.sort();
    for p in files {
        let data = std::fs::read(&p).unwrap();
        let Some((w, h, want)) = reference(&p) else {
            skipped += 1;
            continue;
        };
        let t = std::time::Instant::now();
        match sora_jpeg::decode(&data, sora_jpeg::Limits::default()) {
            Ok((info, px)) => {
                assert_eq!((info.width, info.height), (w, h), "{}", p.display());
                let wrong = px.iter().zip(&want).filter(|(a, b)| a != b).count();
                if wrong > 0 {
                    let i = px.iter().zip(&want).position(|(a, b)| a != b).unwrap() as u32;
                    println!(
                        "{}: {wrong} of {} pixels differ, first at {},{}: {:08x}, not {:08x}",
                        p.display(),
                        px.len(),
                        i % w,
                        i / w,
                        px[i as usize],
                        want[i as usize]
                    );
                    bad += 1;
                }
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                if ms > 20.0 {
                    println!("{}: {w} x {h} in {ms:.0} ms", p.display());
                }
            }
            Err(e) => {
                println!("{}: {e}", p.display());
                bad += 1;
            }
        }
        n += 1;
    }
    println!("{n} pictures compared, {skipped} the reference does not read as RGB");
    assert!(n > 0 && bad == 0, "{bad} differ");
}
