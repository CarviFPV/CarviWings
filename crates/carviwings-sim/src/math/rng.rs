//! Deterministic pseudo-random number generation.
//!
//! Ported from `src/sim/math/rng.ts`.
//!
//! Mission generation must be reproducible from a seed, so the system's
//! randomness is never used for anything that affects gameplay — the one
//! exception is [`generate_seed`], which *picks* a seed rather than consuming
//! one. The algorithm (FNV-1a over the seed text, mulberry32 for the stream)
//! is kept bit-identical to the TypeScript original so a mission laid out by
//! one implementation reproduces under the other during the transition.

use rand::Rng as _;

/// A deterministic pseudo-random stream: mulberry32 over a 32-bit state.
///
/// The stream is infinite and [`Iterator`]-backed, so `rng.next()` yields the
/// next uniform value (always `Some`) and the usual iterator combinators —
/// `take`, `map`, `sum` — work on it for free.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u32,
}

impl Rng {
    /// A generator from a raw 32-bit state. Zero becomes one — the same
    /// guard the TypeScript original applies — so the stream never stalls.
    pub fn from_state(state: u32) -> Self {
        Self {
            state: if state == 0 { 1 } else { state },
        }
    }

    /// A generator seeded from human-typed text, hashed with FNV-1a.
    pub fn from_seed(seed: &str) -> Self {
        Self::from_state(hash_seed(seed))
    }

    /// Uniform in `[min, max)`.
    pub fn range(&mut self, min: f64, max: f64) -> f64 {
        min + self.draw() * (max - min)
    }

    /// Integer in `[min, max]`, inclusive.
    pub fn int(&mut self, min: i64, max: i64) -> i64 {
        min + (self.draw() * (max - min + 1) as f64) as i64
    }

    /// Picks one element; `None` only if the slice is empty.
    ///
    /// (The TypeScript original throws here; Rust hands the empty case back
    /// as `None` and lets the caller decide.)
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            Some(&items[(self.draw() * items.len() as f64) as usize])
        }
    }

    /// One mulberry32 step: uniform in `[0, 1)`.
    fn draw(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64) / 4_294_967_296.0
    }
}

impl Iterator for Rng {
    type Item = f64;

    /// The next uniform value in `[0, 1)`. The stream never ends.
    fn next(&mut self) -> Option<f64> {
        Some(self.draw())
    }
}

/// FNV-1a; turns a human-typed mission seed into a 32-bit state.
///
/// Iterates UTF-16 code units rather than Unicode scalars so that seeds with
/// characters outside ASCII hash exactly as the JavaScript `charCodeAt` loop
/// does.
pub fn hash_seed(seed: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in seed.encode_utf16() {
        hash ^= unit as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

const SEED_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Generates a fresh, human-readable mission seed. This is the one place a
/// non-deterministic source is acceptable: it picks the seed, it does not
/// consume it.
pub fn generate_seed() -> String {
    let mut random = rand::thread_rng();
    (0..8)
        .map(|_| SEED_ALPHABET[random.gen_range(0..SEED_ALPHABET.len())] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_rng() {
        let mut a = Rng::from_seed("ALPHA-1");
        let mut b = Rng::from_seed("ALPHA-1");
        let mut c = Rng::from_seed("ALPHA-2");

        let seq_a: Vec<f64> = (&mut a).take(3).collect();
        let seq_b: Vec<f64> = (&mut b).take(3).collect();
        let seq_c: Vec<f64> = (&mut c).take(3).collect();

        assert_eq!(seq_a, seq_b, "same seed produces the same sequence");
        assert!(
            seq_a.iter().zip(&seq_c).any(|(x, y)| x != y),
            "different seeds diverge"
        );
        assert!(
            seq_a.iter().all(|v| (0.0..1.0).contains(v)),
            "values stay in [0, 1)"
        );
    }

    #[test]
    fn fnv1a_matches_the_known_vectors() {
        // The empty string is the offset basis itself.
        assert_eq!(hash_seed(""), 0x811c_9dc5);
        // Canonical FNV-1a 32-bit test vector.
        assert_eq!(hash_seed("a"), 0xe40c_292c);
        assert_eq!(hash_seed("foobar"), 0xbf9cf968);
    }

    #[test]
    fn parity_with_the_typescript_original() {
        // Values produced by running `src/sim/math/rng.ts` under Node for the
        // seed "ALPHA-1" (hash 0xa9676d99). Bit-identical output is the point:
        // a mission laid out by one implementation reproduces under the other
        // while both ship during the transition.
        assert_eq!(hash_seed("ALPHA-1"), 0xa967_6d99);
        let mut rng = Rng::from_seed("ALPHA-1");
        let expected = [
            0.393735388526693,
            0.9548688435461372,
            0.007707701995968819,
            0.9508414028678089,
            0.16005455912090838,
        ];
        for want in expected {
            assert_eq!(
                rng.next().unwrap(),
                want,
                "mulberry32 stream matches the TypeScript original"
            );
        }
    }

    #[test]
    fn zero_state_does_not_stall() {
        let mut rng = Rng::from_state(0);
        let first = rng.next().unwrap();
        assert!(first > 0.0, "a zero seed is lifted to one before drawing");
    }

    #[test]
    fn int_and_pick_stay_in_range() {
        let mut rng = Rng::from_seed("range-check");
        for _ in 0..1000 {
            let v = rng.int(-5, 5);
            assert!((-5..=5).contains(&v), "int stays inside [-5, 5]");
        }
        let items = ["a", "b", "c"];
        for _ in 0..100 {
            assert!(items.contains(rng.pick(&items).unwrap()));
        }
        assert!(
            rng.pick::<&str>(&[]).is_none(),
            "an empty slice is None, not a panic"
        );
    }

    #[test]
    fn generated_seeds_look_like_seeds() {
        for _ in 0..20 {
            let seed = generate_seed();
            assert_eq!(seed.len(), 8);
            assert!(seed
                .chars()
                .all(|c| "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(c)));
        }
    }
}
