//! Decodes streams (Annex B: units after start codes) and writes the pictures in the order they are
//! shown: `SORA_H264=in.264:out.yuv`. For comparing with other decoders by hand.

mod units;

use std::sync::Arc;

use sora_h264::{Decoder, Picture};
use units::units;

fn write(out: &mut Vec<u8>, p: &Picture) {
    for i in 0..3 {
        let (data, stride, [w, h]) = p.plane(i);
        data.chunks(stride)
            .take(h)
            .for_each(|r| out.extend_from_slice(&r[..w]));
    }
}

#[test]
fn compare() {
    let Ok(what) = std::env::var("SORA_H264") else {
        return;
    };
    let (from, to) = what.split_once(':').unwrap();
    let data = std::fs::read(from).unwrap();
    let mut d = Decoder::new();
    let mut waiting: Vec<Arc<Picture>> = Vec::new();
    let mut out = Vec::new();
    let mut n = 0;
    let start = std::time::Instant::now();
    let mut show = |p: Option<Arc<Picture>>, waiting: &mut Vec<Arc<Picture>>, all: bool| {
        if let Some(p) = p {
            n += 1;
            waiting.push(p);
        }
        waiting.sort_by_key(|p| (p.group, p.order));
        while waiting.len() > if all { 0 } else { 16 } {
            write(&mut out, &waiting.remove(0));
        }
    };
    for unit in units(&data) {
        match d.unit(unit) {
            Ok(p) => show(p, &mut waiting, false),
            Err(e) => println!("{e}"),
        }
        if let Some(e) = d.trouble() {
            println!("trouble: {e}");
        }
    }
    let last = d.finish();
    show(last, &mut waiting, true);
    println!("{n} pictures in {:?}", start.elapsed());
    std::fs::write(to, out).unwrap();
}
