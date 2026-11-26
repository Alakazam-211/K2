//! A Python-compatible random generator: the same numbers as CPython's `random.Random(seed)`
//! for an integer seed, so a generator ported from Python writes the same bytes (the packs'
//! corpus generators; tests/data/pyrandom pins it against CPython).
//!
//! The core is MT19937 seeded as CPython seeds it from an integer: the seed's absolute value cut
//! into 32-bit words, least significant first (one zero word for 0), through `init_by_array`.
//! On top of it, the derivations CPython's `random` module uses:
//! - `random()`: 53 bits from two outputs, `(a >> 5) * 2^26 + (b >> 6)`, over `2^53`;
//! - `getrandbits(k)`: 32-bit outputs filled least significant word first, the last one shifted
//!   right to its remaining bits;
//! - `_randbelow(n)`: `getrandbits(n.bit_length())` until it is below `n` (0 for `n == 0`);
//! - `randrange`, `randint`, `choice` and `uniform` as `random.py` builds them on those.
//!
//! Integers are `i128` here (widths up to `2^64`): wider than any range a generator draws from.

const N: usize = 624;
const M: usize = 397;
const MATRIX_A: u32 = 0x9908_b0df;
const UPPER: u32 = 0x8000_0000;
const LOWER: u32 = 0x7fff_ffff;

/// CPython's `random.Random`, for integer seeds.
#[derive(Clone)]
pub struct PyRandom {
    mt: [u32; N],
    i: usize,
}

impl PyRandom {
    /// `random.Random(seed)`.
    pub fn new(seed: i128) -> PyRandom {
        let mut a = seed.unsigned_abs();
        let mut key = Vec::new();
        while a != 0 {
            key.push(a as u32);
            a >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        PyRandom::from_key(&key)
    }

    /// `init_by_array(key)`: the seeding CPython uses for an integer seed's words.
    pub fn from_key(key: &[u32]) -> PyRandom {
        let mut r = PyRandom::from_u32(19_650_218);
        let mt = &mut r.mt;
        let (mut i, mut j) = (1usize, 0usize);
        for _ in 0..N.max(key.len()) {
            let prev = mt[i - 1] ^ (mt[i - 1] >> 30);
            mt[i] = (mt[i] ^ prev.wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            let prev = mt[i - 1] ^ (mt[i - 1] >> 30);
            mt[i] = (mt[i] ^ prev.wrapping_mul(1_566_083_941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
        }
        mt[0] = 0x8000_0000;
        r.i = N;
        r
    }

    /// `init_genrand(s)`.
    fn from_u32(s: u32) -> PyRandom {
        let mut mt = [0u32; N];
        mt[0] = s;
        for k in 1..N {
            mt[k] = 1_812_433_253u32
                .wrapping_mul(mt[k - 1] ^ (mt[k - 1] >> 30))
                .wrapping_add(k as u32);
        }
        PyRandom { mt, i: N }
    }

    /// One 32-bit output (`genrand_uint32`).
    pub fn next_u32(&mut self) -> u32 {
        if self.i >= N {
            for k in 0..N {
                let y = (self.mt[k] & UPPER) | (self.mt[(k + 1) % N] & LOWER);
                let mag = if y & 1 == 1 { MATRIX_A } else { 0 };
                self.mt[k] = self.mt[(k + M) % N] ^ (y >> 1) ^ mag;
            }
            self.i = 0;
        }
        let mut y = self.mt[self.i];
        self.i += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// `random()`: a float in [0, 1) with 53 random bits.
    pub fn random(&mut self) -> f64 {
        let a = self.next_u32() >> 5;
        let b = self.next_u32() >> 6;
        (a as f64 * 67_108_864.0 + b as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `getrandbits(k)`, for `k` from 0 to 64.
    pub fn getrandbits(&mut self, k: u32) -> u64 {
        assert!(k <= 64, "getrandbits({k}): at most 64 bits here");
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return u64::from(self.next_u32() >> (32 - k));
        }
        let low = u64::from(self.next_u32());
        let high = u64::from(self.next_u32() >> (64 - k));
        low | (high << 32)
    }

    /// `_randbelow(n)`: uniform in [0, n), for `n` up to `2^64`.
    pub fn randbelow(&mut self, n: i128) -> i128 {
        assert!((0..=1 << 64).contains(&n), "randbelow({n}): 0 to 2^64 here");
        if n == 0 {
            return 0;
        }
        let k = 128 - n.leading_zeros();
        if k > 64 {
            // n == 2^64: 65 bits, which CPython draws as three words (the top one shifted to 1)
            loop {
                let low = i128::from(self.getrandbits(64));
                let top = i128::from(self.next_u32() >> 31);
                let r = low | (top << 64);
                if r < n {
                    return r;
                }
            }
        }
        loop {
            let r = i128::from(self.getrandbits(k));
            if r < n {
                return r;
            }
        }
    }

    /// `randrange(stop)`: [0, stop); `stop` must be positive.
    pub fn randrange(&mut self, stop: i128) -> i128 {
        assert!(stop > 0, "randrange({stop}): empty range");
        self.randbelow(stop)
    }

    /// `randrange(start, stop)`: [start, stop); the range must not be empty.
    pub fn randrange2(&mut self, start: i128, stop: i128) -> i128 {
        let width = stop - start;
        assert!(width > 0, "randrange({start}, {stop}): empty range");
        start + self.randbelow(width)
    }

    /// `randrange(start, stop, step)`, for a positive `step`; the range must not be empty.
    pub fn randrange3(&mut self, start: i128, stop: i128, step: i128) -> i128 {
        if step == 1 {
            return self.randrange2(start, stop);
        }
        assert!(step > 0, "randrange step {step}: positive steps here");
        let n = (stop - start + step - 1).div_euclid(step);
        assert!(n > 0, "randrange({start}, {stop}, {step}): empty range");
        start + step * self.randbelow(n)
    }

    /// `randint(a, b)`: [a, b], both ends included.
    pub fn randint(&mut self, a: i128, b: i128) -> i128 {
        self.randrange2(a, b + 1)
    }

    /// `choice(seq)`, as the index it picks in a sequence of `len` items (`len` > 0).
    pub fn choice_index(&mut self, len: usize) -> usize {
        assert!(len > 0, "choice from an empty sequence");
        self.randbelow(len as i128) as usize
    }

    /// `choice(seq)`.
    pub fn choice<'a, T>(&mut self, seq: &'a [T]) -> &'a T {
        &seq[self.choice_index(seq.len())]
    }

    /// `uniform(a, b)`: `a + (b - a) * random()`.
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mt19937_reference_outputs() {
        // the reference implementation's first outputs for init_by_array({0x123, 0x234, 0x345,
        // 0x456}) (mt19937ar.c's own test vector)
        let mut r = PyRandom::from_key(&[0x123, 0x234, 0x345, 0x456]);
        let first: Vec<u32> = (0..5).map(|_| r.next_u32()).collect();
        let want = [
            1_067_595_299,
            955_945_823,
            477_289_528,
            4_107_218_783,
            4_228_976_476,
        ];
        assert_eq!(first, want);
    }

    #[test]
    fn seed_words() {
        let a = PyRandom::new(-7).next_u32();
        assert_eq!(
            a,
            PyRandom::new(7).next_u32(),
            "a negative seed seeds as its absolute value"
        );
        let mut z = PyRandom::new(0);
        assert_eq!(z.next_u32(), PyRandom::from_key(&[0]).next_u32());
    }
}
