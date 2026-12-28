//! Argon2id, version 1.3 (RFC 9106): turns a password into a key or a stored check, at a price
//! in memory that makes trying passwords in bulk expensive, on graphics cards too.
//!
//! The caller lends the memory ([`Params::blocks`] blocks of 1 KiB), which is erased before the
//! call returns. The lanes are computed one after the other: more than one costs the login the
//! same and helps only an attacker with many cores.
//!
//! **Not constant time, by design:** in the first half of the first pass the memory is read in
//! an order that depends on the parameters alone; after that it depends on the password (this is
//! the "id"). The salt keeps what the caches may show of it from being compared with a list made
//! beforehand.

use crate::hash::Blake2b;
use crate::zeroize::{Zeroize, scrub_stack};
use crate::{Error, Result};

const VERSION: u32 = 0x13;
/// Argon2id's number among the three kinds of Argon2.
const KIND: u32 = 2;
/// Parts of a lane; within one, no lane reads what another is writing.
const SLICES: usize = 4;
/// Addresses in one block of them.
const ADDRESSES: usize = 128;

/// 1 KiB of the working memory.
#[derive(Clone)]
#[repr(align(64))]
pub struct Block([u64; 128]);

impl Block {
    pub const ZERO: Block = Block([0; 128]);

    pub fn fill(&mut self, word: u64) {
        self.0.fill(word);
    }

    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    fn load(&mut self, bytes: &[u8; 1024]) {
        for (w, b) in self.0.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *w = u64::from_le_bytes(*b);
        }
    }
}

/// How much a computation costs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Params {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

impl Params {
    /// The RFC's bounds: at least one pass, one lane and 8 KiB for each lane.
    pub const fn new(memory_kib: u32, passes: u32, lanes: u32) -> Result<Params> {
        // (No more than 2^24 - 1 lanes, so the product cannot overflow.)
        if passes == 0 || lanes == 0 || lanes > 0xff_ffff || memory_kib < 8 * lanes {
            return Err(Error::InvalidLength);
        }
        Ok(Params {
            memory_kib,
            passes,
            lanes,
        })
    }

    pub const fn memory_kib(&self) -> u32 {
        self.memory_kib
    }

    pub const fn passes(&self) -> u32 {
        self.passes
    }

    pub const fn lanes(&self) -> u32 {
        self.lanes
    }

    /// Blocks in a slice of a lane.
    const fn segment(&self) -> usize {
        self.memory_kib as usize / (SLICES * self.lanes as usize)
    }

    /// Blocks of memory the computation needs.
    pub const fn blocks(&self) -> usize {
        self.segment() * SLICES * self.lanes as usize
    }
}

/// Fills `out` (4 bytes or more) from `password` and `salt` (8 bytes or more, random, never used
/// twice). `memory` holds [`Params::blocks`] blocks or more; those are all zero afterwards.
pub fn argon2id(
    params: &Params,
    password: &[u8],
    salt: &[u8],
    out: &mut [u8],
    memory: &mut [Block],
) -> Result<()> {
    argon2id_keyed(params, password, salt, &[], &[], out, memory)
}

/// [`argon2id`] with the RFC's two optional inputs: a `secret` kept apart from the result, and
/// `ad`, data the result is bound to.
pub fn argon2id_keyed(
    params: &Params,
    password: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
    memory: &mut [Block],
) -> Result<()> {
    let long = |b: &[u8]| u32::try_from(b.len()).is_err();
    if salt.len() < 8
        || out.len() < 4
        || [password, salt, secret, ad, &*out]
            .map(long)
            .contains(&true)
    {
        return Err(Error::InvalidLength);
    }
    let memory = memory
        .get_mut(..params.blocks())
        .ok_or(Error::InvalidLength)?;
    work(params, [password, salt, secret, ad], out, memory);
    for b in memory {
        b.0.zeroize();
    }
    scrub_stack();
    Ok(())
}

#[inline(never)]
pub(crate) fn work(params: &Params, inputs: [&[u8]; 4], out: &mut [u8], memory: &mut [Block]) {
    let lane_len = params.segment() * SLICES;
    first_blocks(params, inputs, out.len(), memory);
    for pass in 0..params.passes {
        for slice in 0..SLICES {
            for lane in 0..params.lanes as usize {
                fill_segment(params, memory, pass, slice, lane);
            }
        }
    }
    // The result is the hash of the last blocks of all lanes together.
    let (first, rest) = memory.split_at_mut(lane_len);
    let sum = &mut first[lane_len - 1];
    for lane in rest.chunks_exact(lane_len) {
        for (s, w) in sum.0.iter_mut().zip(&lane[lane_len - 1].0) {
            *s ^= w;
        }
    }
    long_hash(
        |h| sum.0.iter().for_each(|w| h.update(&w.to_le_bytes())),
        out,
    );
}

/// The first two blocks of each lane, from everything that goes in.
fn first_blocks(params: &Params, inputs: [&[u8]; 4], out_len: usize, memory: &mut [Block]) {
    let mut h = Blake2b::new(64);
    for n in [
        params.lanes,
        out_len as u32,
        params.memory_kib,
        params.passes,
        VERSION,
        KIND,
    ] {
        h.update(&n.to_le_bytes());
    }
    for input in inputs {
        h.update(&(input.len() as u32).to_le_bytes());
        h.update(input);
    }
    let mut seed = [0; 64];
    h.finalize_into(&mut seed);
    let mut bytes = [0; 1024];
    let lanes = memory.chunks_exact_mut(params.segment() * SLICES);
    for (lane, blocks) in lanes.enumerate() {
        for (i, b) in blocks[..2].iter_mut().enumerate() {
            let input = |h: &mut Blake2b| {
                h.update(&seed);
                h.update(&(i as u32).to_le_bytes());
                h.update(&(lane as u32).to_le_bytes());
            };
            long_hash(input, &mut bytes);
            b.load(&bytes);
        }
    }
    bytes.zeroize();
    seed.zeroize();
}

/// The RFC's H': BLAKE2b stretched to any length, half of each digest at a time.
fn long_hash(input: impl Fn(&mut Blake2b), out: &mut [u8]) {
    let len = (out.len() as u32).to_le_bytes();
    let mut h = Blake2b::new(out.len().min(64));
    h.update(&len);
    input(&mut h);
    if out.len() <= 64 {
        return h.finalize_into(out);
    }
    let mut v = [0; 64];
    h.finalize_into(&mut v);
    let mut out = out;
    loop {
        let (now, rest) = out.split_at_mut(32);
        now.copy_from_slice(&v[..32]);
        out = rest;
        if out.len() <= 64 {
            Blake2b::digest(&[&v], out);
            break;
        }
        let last = v;
        Blake2b::digest(&[&last], &mut v);
    }
    v.zeroize();
}

fn fill_segment(params: &Params, memory: &mut [Block], pass: u32, slice: usize, lane: usize) {
    let segment = params.segment();
    let lane_len = segment * SLICES;
    let by_position = pass == 0 && slice < SLICES / 2;
    let mut addresses = Block::ZERO;
    let mut new = Block::ZERO;
    // The first two blocks of a lane are there already.
    let start = if pass == 0 && slice == 0 { 2 } else { 0 };
    for i in start..segment {
        let column = slice * segment + i;
        let at = lane * lane_len + column;
        let before = lane * lane_len + (column + lane_len - 1) % lane_len;
        let random = if by_position {
            if i % ADDRESSES == 0 || i == start {
                addresses = Block::ZERO;
                addresses.0[..7].copy_from_slice(&[
                    pass as u64,
                    lane as u64,
                    slice as u64,
                    memory.len() as u64,
                    params.passes as u64,
                    KIND as u64,
                    (i / ADDRESSES) as u64 + 1,
                ]);
                mix(&mut addresses);
                mix(&mut addresses);
            }
            addresses.0[i % ADDRESSES]
        } else {
            memory[before].0[0]
        };
        let from = reference(params, pass, slice, lane, i, random);
        let both = memory[before].0.iter().zip(&memory[from].0);
        for (n, (a, b)) in new.0.iter_mut().zip(both) {
            *n = a ^ b;
        }
        mix(&mut new);
        for (d, n) in memory[at].0.iter_mut().zip(&new.0) {
            *d = if pass == 0 { *n } else { *d ^ n };
        }
    }
    new.0.zeroize();
}

/// Which finished block the next one is mixed with (RFC 9106 section 3.4.2): in the lane that
/// `random` names, nearer ones more often.
fn reference(
    params: &Params,
    pass: u32,
    slice: usize,
    lane: usize,
    i: usize,
    random: u64,
) -> usize {
    let segment = params.segment();
    let lane_len = segment * SLICES;
    // In the first slice there is nothing to read in the other lanes yet.
    let from = if pass == 0 && slice == 0 {
        lane
    } else {
        ((random >> 32) % params.lanes as u64) as usize
    };
    // The slices that no lane is writing now, and in its own lane what comes before this block
    // but the one directly before, which is mixed in anyway.
    let done = if pass == 0 { slice } else { SLICES - 1 } * segment;
    let choices = if from == lane {
        done + i - 1
    } else {
        done - (i == 0) as usize
    } as u64;
    let x = random & 0xffff_ffff;
    let back = (choices * ((x * x) >> 32)) >> 32;
    let start = if pass == 0 { 0 } else { (slice + 1) * segment };
    from * lane_len + (start + (choices - 1 - back) as usize) % lane_len
}

/// The RFC's G, of two blocks whose XOR is in `z`; the result takes its place. (In place, and one
/// copy only: the stack this uses has to fit what is scrubbed afterwards.)
fn mix(z: &mut Block) {
    let mut r = z.clone();
    for row in z.0.as_chunks_mut::<16>().0 {
        permute(row);
    }
    for c in 0..8 {
        let mut column = [0; 16];
        for j in 0..8 {
            column[2 * j] = z.0[16 * j + 2 * c];
            column[2 * j + 1] = z.0[16 * j + 2 * c + 1];
        }
        permute(&mut column);
        for j in 0..8 {
            z.0[16 * j + 2 * c] = column[2 * j];
            z.0[16 * j + 2 * c + 1] = column[2 * j + 1];
        }
    }
    for (z, r) in z.0.iter_mut().zip(&r.0) {
        *z ^= r;
    }
    r.0.zeroize();
}

/// The RFC's P: a round of BLAKE2b without a message, its additions with a product mixed in.
#[inline(always)]
fn permute(v: &mut [u64; 16]) {
    #[inline(always)]
    fn add(a: u64, b: u64) -> u64 {
        let product = (a as u32 as u64).wrapping_mul(b as u32 as u64);
        a.wrapping_add(b).wrapping_add(product << 1)
    }
    let mut g = |a: usize, b: usize, c: usize, d: usize| {
        v[a] = add(v[a], v[b]);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = add(v[c], v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = add(v[a], v[b]);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = add(v[c], v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    };
    g(0, 4, 8, 12);
    g(1, 5, 9, 13);
    g(2, 6, 10, 14);
    g(3, 7, 11, 15);
    g(0, 5, 10, 15);
    g(1, 6, 11, 12);
    g(2, 7, 8, 13);
    g(3, 4, 9, 14);
}
