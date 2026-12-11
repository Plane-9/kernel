// SPDX-License-Identifier: MPL-2.0

//! ChaCha20 keystream, keyed on first use from RDRAND and TSC jitter.

use core::arch::x86_64::_rdtsc;

use spin::Mutex;
use x86_64::instructions::random::RdRand;

static RNG: Mutex<Option<ChaCha20>> = Mutex::new(None);

pub fn fill(buf: &mut [u8]) {
    let mut rng = RNG.lock();
    rng.get_or_insert_with(|| ChaCha20::new(seed())).fill(buf);
}

/// 256 bits of key. Without RDRAND, only the timestamp counter's jitter goes in.
fn seed() -> [u32; 8] {
    let rdrand = RdRand::new();
    let mut key = [0u32; 8];
    for word in &mut key {
        let mut value = tsc_jitter();
        if let Some(r) = rdrand.and_then(|r| r.get_u32()) {
            value ^= r;
        }
        *word = value;
    }
    key
}

/// The low bits of how long a little busy work takes.
fn tsc_jitter() -> u32 {
    let mut mixed = 0u64;
    for _ in 0..32 {
        let start = unsafe { _rdtsc() };
        core::hint::black_box(&mut mixed);
        let delta = unsafe { _rdtsc() }.wrapping_sub(start);
        mixed = mixed.rotate_left(5) ^ delta ^ start;
    }
    (mixed ^ (mixed >> 32)) as u32
}

struct ChaCha20 {
    key: [u32; 8],
    counter: u64,
    /// Bytes of the current block not handed out yet.
    block: [u8; 64],
    used: usize,
}

impl ChaCha20 {
    fn new(key: [u32; 8]) -> Self {
        Self {
            key,
            counter: 0,
            block: [0; 64],
            used: 64,
        }
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for byte in buf {
            if self.used == self.block.len() {
                self.block = block(&self.key, self.counter);
                self.counter = self.counter.wrapping_add(1);
                self.used = 0;
            }
            *byte = self.block[self.used];
            self.used += 1;
        }
    }
}

/// One 64-byte ChaCha20 block (RFC 8439 layout, with a 64-bit counter and a zero nonce).
fn block(key: &[u32; 8], counter: u64) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    state[4..12].copy_from_slice(key);
    state[12] = counter as u32;
    state[13] = (counter >> 32) as u32;

    let mut x = state;
    for _ in 0..10 {
        quarter_round(&mut x, 0, 4, 8, 12);
        quarter_round(&mut x, 1, 5, 9, 13);
        quarter_round(&mut x, 2, 6, 10, 14);
        quarter_round(&mut x, 3, 7, 11, 15);
        quarter_round(&mut x, 0, 5, 10, 15);
        quarter_round(&mut x, 1, 6, 11, 12);
        quarter_round(&mut x, 2, 7, 8, 13);
        quarter_round(&mut x, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&x[i].wrapping_add(state[i]).to_le_bytes());
    }
    out
}

fn quarter_round(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    x[a] = x[a].wrapping_add(x[b]);
    x[d] = (x[d] ^ x[a]).rotate_left(16);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] = (x[b] ^ x[c]).rotate_left(12);
    x[a] = x[a].wrapping_add(x[b]);
    x[d] = (x[d] ^ x[a]).rotate_left(8);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] = (x[b] ^ x[c]).rotate_left(7);
}
