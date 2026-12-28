//! BLAKE2b (RFC 7693) and Argon2id (RFC 9106): the RFCs' vectors, the answers of the reference
//! implementation (`tests/oracle/gen_argon2.py`), the refusals, and what is erased.

mod common;

use common::hex;
use sora_crypto::Error;
use sora_crypto::hash::Blake2b;
use sora_crypto::kdf::argon2::{Block, Params, argon2id, argon2id_keyed};

fn field(s: &str) -> Vec<u8> {
    if s == "-" { Vec::new() } else { hex(s) }
}

fn memory(p: &Params) -> Vec<Block> {
    vec![Block::ZERO; p.blocks()]
}

#[test]
fn blake2b_rfc7693() {
    let mut out = [0; 64];
    Blake2b::digest(&[b"abc"], &mut out);
    assert_eq!(
        out.to_vec(),
        hex(
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d1\
             7d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        )
    );
}

#[test]
fn argon2id_rfc9106() {
    let p = Params::new(32, 3, 4).unwrap();
    let mut tag = [0; 32];
    argon2id_keyed(
        &p,
        &[1; 32],
        &[2; 16],
        &[3; 8],
        &[4; 12],
        &mut tag,
        &mut memory(&p),
    )
    .unwrap();
    assert_eq!(
        tag.to_vec(),
        hex("0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659")
    );
}

#[test]
fn reference_implementation() {
    let (mut argon, mut blake) = (0, 0);
    for line in include_str!("vectors/oracle/argon2.txt").lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f[0] == "b" {
            let (msg, want) = (field(f[1]), field(f[2]));
            // Whole, and cut in two pieces at every kind of place.
            for cut in [0, 1, 127, 128, 129, 500, msg.len()] {
                let (a, b) = msg.split_at(cut.min(msg.len()));
                let mut out = vec![0; want.len()];
                Blake2b::digest(&[a, b], &mut out);
                assert_eq!(out, want, "blake2b, {} bytes cut at {cut}", msg.len());
            }
            blake += 1;
            continue;
        }
        let n = |i: usize| f[i].parse::<u32>().unwrap();
        let p = Params::new(n(1), n(2), n(3)).unwrap();
        let want = field(f[8]);
        // Dirty and longer than needed: neither may matter.
        let mut mem = vec![Block::ZERO; p.blocks() + 3];
        for b in &mut mem {
            b.fill(0xdead_beef_0bad_cafe);
        }
        let mut out = vec![0; want.len()];
        argon2id_keyed(
            &p,
            &field(f[4]),
            &field(f[5]),
            &field(f[6]),
            &field(f[7]),
            &mut out,
            &mut mem,
        )
        .unwrap();
        assert_eq!(out, want, "argon2id {p:?}");
        assert!(mem[..p.blocks()].iter().all(Block::is_zero), "not erased");
        assert!(!mem[p.blocks()].is_zero(), "touched what is not its own");
        argon += 1;
    }
    assert_eq!((argon, blake), (59, 104));
}

#[test]
fn refuses_what_the_rfc_does_not_allow() {
    for (m, t, p) in [(7, 1, 1), (15, 1, 2), (8, 0, 1), (8, 1, 0), (0, 0, 0)] {
        assert_eq!(Params::new(m, t, p).err(), Some(Error::InvalidLength));
    }
    assert!(
        Params::new(u32::MAX, 1, u32::MAX).is_err(),
        "8 * lanes overflows"
    );
    let p = Params::new(8, 1, 1).unwrap();
    let mut mem = memory(&p);
    let mut out = [7; 32];
    let e = Err(Error::InvalidLength);
    assert_eq!(argon2id(&p, b"x", &[0; 7], &mut out, &mut mem), e, "salt");
    assert_eq!(argon2id(&p, b"x", &[0; 8], &mut out[..3], &mut mem), e);
    assert_eq!(argon2id(&p, b"x", &[0; 8], &mut out, &mut mem[..7]), e);
    assert_eq!(out, [7; 32], "a refusal writes nothing");
}

/// What the login uses, timed: `cargo test -p sora-crypto --release --test argon2 -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn speed() {
    for (m, t) in [(19 * 1024, 2), (46 * 1024, 1), (64 * 1024, 3)] {
        let p = Params::new(m, t, 1).unwrap();
        let mut mem = memory(&p);
        let mut out = [0; 32];
        let mut ms: Vec<f64> = (0..15)
            .map(|_| {
                let t = std::time::Instant::now();
                argon2id(&p, b"password", &[9; 16], &mut out, &mut mem).unwrap();
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{m} KiB, {t} passes: {:.1} ms (median of 15)", ms[7]);
    }
}
