//! Small streams, one for each group of tools: every sample is as ffmpeg decodes it.

mod units;

use std::sync::Arc;

use sora_h264::{Decoder, Error, Picture};
use units::units;

/// The pictures of a stream in the order they are shown.
fn pictures(data: &[u8]) -> Vec<Arc<Picture>> {
    let mut d = Decoder::new();
    let mut out = Vec::new();
    for unit in units(data) {
        out.extend(d.unit(unit).unwrap());
        assert_eq!(d.trouble(), None);
    }
    out.extend(d.finish());
    out.sort_by_key(|p| (p.group, p.order));
    out
}

/// FNV-1a of all samples that are shown.
fn hash(pictures: &[Arc<Picture>]) -> u64 {
    let mut v = 0xcbf2_9ce4_8422_2325;
    for p in pictures {
        for i in 0..3 {
            let (data, stride, [w, h]) = p.plane(i);
            for b in data.chunks(stride).take(h).flat_map(|r| &r[..w]) {
                v = (v ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    v
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}.264", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).unwrap()
}

#[test]
fn the_same_as_ffmpeg() {
    #[rustfmt::skip]
    let streams = [
        ("baseline", [70, 52], 12, 0xeb77_3945_bd53_b3d1),
        ("high-spatial", [64, 64], 10, 0x7904_01cb_4524_a7aa),
        ("high-variable", [70, 52], 12, 0x0cd8_d7a6_02aa_9b5c),
        ("main-temporal", [70, 52], 12, 0xd85c_7bb3_bcf8_f1c9),
        ("open-groups", [64, 48], 16, 0x4c7e_cd43_88c3_ba4a),
        ("raw-variable", [32, 32], 3, 0x952a_3661_091d_6204),
        ("raw", [32, 32], 3, 0x952a_3661_091d_6204),
        ("slices", [70, 52], 12, 0x98b2_8d88_80cd_3727),
        ("small-parts", [48, 48], 8, 0xa445_5aa7_5dae_fb97),
        ("weights-variable", [64, 48], 16, 0x6997_0951_a51f_cc82),
        ("weights", [64, 48], 16, 0x6997_0951_a51f_cc82),
    ];
    for (name, size, n, want) in streams {
        let all = pictures(&fixture(name));
        assert_eq!(all.len(), n, "{name}");
        assert!(all.iter().all(|p| p.shown == size), "{name}");
        assert_eq!(hash(&all), want, "{name}");
    }
}

/// From the middle on, without what the pictures there are made from: they are shown all the same,
/// and the next one that needs no other is right again.
#[test]
fn from_the_middle() {
    let data = fixture("open-groups");
    let units = units(&data);
    let all = pictures(&data);
    let mut d = Decoder::new();
    for u in units.iter().filter(|u| matches!(u[0] & 31, 7 | 8)) {
        d.unit(u).unwrap();
    }
    let slices: Vec<_> = units
        .iter()
        .filter(|u| matches!(u[0] & 31, 1 | 5))
        .collect();
    let mut out = Vec::new();
    for u in &slices[3..] {
        out.extend(d.unit(u).unwrap());
    }
    out.extend(d.finish());
    assert!(d.trouble().is_some());
    assert!(out.len() >= all.len() - 5, "{}", out.len());
    let last = out.iter().max_by_key(|p| (p.group, p.order)).unwrap();
    let want = all.last().unwrap();
    assert_eq!(last.plane(0).0, want.plane(0).0);
}

/// What cannot be read is named.
#[test]
fn others_are_refused() {
    let mut d = Decoder::new();
    // High 10, 4:2:0: more than 8 bits.
    let e = d.unit(&[0x67, 110, 0, 30, 0b1010_0110, 0b1110_0000]).err();
    assert!(
        matches!(e, Some(Error::Unsupported(what)) if what.contains("8 bits")),
        "{e:?}"
    );
    // High 4:4:4.
    let e = d.unit(&[0x67, 244, 0, 30, 0b1001_0000, 0x80]).err();
    assert!(
        matches!(e, Some(Error::Unsupported(what)) if what.contains("4:2:0")),
        "{e:?}"
    );
    // A slice without anything before it: nothing to show, and it says so.
    assert!(d.unit(&[0x65, 0x88, 0x84, 0]).is_ok_and(|p| p.is_none()));
    assert!(matches!(d.trouble(), Some(Error::Damaged(_))));
    assert!(d.finish().is_none());
}
