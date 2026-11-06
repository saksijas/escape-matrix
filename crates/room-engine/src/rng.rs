//! Seeded draws (design §5.11; retarget Task 4).
//!
//! Every random choice seeds a fresh generator from the room's `rng_seed`
//! and the draw's purpose (plus day and round where they apply), so a
//! restart needs no saved RNG state and a replay draws the same. The cast
//! draw uses `draw_seed(rng_seed, &["cast"])`; later draws (challenge
//! turns, births, mutations) add their own parts, e.g.
//! `&["challenge", "1", "2"]` for day 1, round 2.

/// FNV-1a 64 over the room's seed and each part (each part is followed by
/// a 0xff separator, which no UTF-8 text contains).
pub fn draw_seed(rng_seed: u64, parts: &[&str]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET;
    let mut feed = |byte: u8| {
        h ^= u64::from(byte);
        h = h.wrapping_mul(PRIME);
    };
    rng_seed.to_le_bytes().into_iter().for_each(&mut feed);
    for part in parts {
        part.bytes().for_each(&mut feed);
        feed(0xff);
    }
    h
}

/// SplitMix64: small, fast, and identical on every platform.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// `Rng::new(draw_seed(rng_seed, parts))`.
    pub fn for_draw(rng_seed: u64, parts: &[&str]) -> Self {
        Self::new(draw_seed(rng_seed, parts))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (rejection sampling, no modulo bias). `n > 0`.
    pub fn below(&mut self, n: u64) -> u64 {
        assert!(n > 0, "Rng::below(0)");
        let zone = u64::MAX - u64::MAX % n;
        loop {
            let x = self.next_u64();
            if x < zone {
                return x % n;
            }
        }
    }

    // v0 Task 10
    /// Uniform in `[0, 1)`: the top 53 bits of one draw.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Fisher–Yates, in place.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = usize::try_from(self.below(i as u64 + 1)).expect("index fits usize");
            items.swap(i, j);
        }
    }
}
