//! Deterministic pseudo-random numbers. Mirrors `math/rng.ts` bit for bit, so a
//! mission seed lays out the same mission in either language.

/// FNV-1a over the seed's UTF-16 code units — what `charCodeAt` walks.
pub fn hash_seed(seed: &str) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for unit in seed.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x01000193);
    }
    hash
}

/// mulberry32.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u32,
}

impl Rng {
    pub fn from_seed(seed: &str) -> Self {
        Rng::from_u32(hash_seed(seed))
    }

    pub fn from_u32(seed: u32) -> Self {
        Rng { state: if seed == 0 { 1 } else { seed } }
    }

    /// Uniform in [0, 1). Named as the TypeScript names it.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b79f5);
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }

    /// Uniform in [min, max).
    pub fn range(&mut self, min: f64, max: f64) -> f64 {
        min + self.next() * (max - min)
    }

    /// Integer in [min, max].
    pub fn int(&mut self, min: i64, max: i64) -> i64 {
        min + (self.next() * (max - min + 1) as f64).floor() as i64
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get((self.next() * items.len() as f64).floor() as usize)
    }

    pub fn state(&self) -> u32 {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_reference_values() {
        // FNV-1a 32 of the empty string is the offset basis.
        assert_eq!(hash_seed(""), 0x811c9dc5);
        assert_eq!(hash_seed("a"), 0xe40c292c);
    }

    #[test]
    fn deterministic_and_in_range() {
        let mut a = Rng::from_seed("ALPS2026");
        let mut b = Rng::from_seed("ALPS2026");
        for _ in 0..1000 {
            let x = a.next();
            assert_eq!(x, b.next());
            assert!((0.0..1.0).contains(&x));
        }
        let mut c = Rng::from_u32(7);
        for _ in 0..1000 {
            let i = c.int(-3, 3);
            assert!((-3..=3).contains(&i));
        }
    }
}
