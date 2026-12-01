//! A small seeded random number generator.
//!
//! The generator is hand-written so a given seed gives the same data on every machine and
//! every dependency version.

pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng { state: seed }
    }

    /// Derive an independent generator, so adding draws in one place doesn't shift another.
    pub fn fork(&mut self, salt: u64) -> Rng {
        Rng::new(self.next_u64() ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    // SplitMix64.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);

        let mut z = self.state;

        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);

        z ^ (z >> 31)
    }

    /// A float in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn chance(&mut self, probability: f64) -> bool {
        self.unit() < probability
    }

    /// An integer in `[low, high)`.
    pub fn range(&mut self, low: i64, high: i64) -> i64 {
        if high <= low {
            return low;
        }

        low + (self.next_u64() % (high - low) as u64) as i64
    }

    pub fn index(&mut self, len: usize) -> usize {
        self.range(0, len as i64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.index(items.len())]
    }

    /// Pick a value by relative weight.
    pub fn weighted<T: Copy>(&mut self, choices: &[(T, f64)]) -> T {
        let total: f64 = choices.iter().map(|(_, weight)| weight).sum();
        let mut target = self.unit() * total;

        for (value, weight) in choices {
            if target < *weight {
                return *value;
            }

            target -= weight;
        }

        choices[choices.len() - 1].0
    }

    /// Sample from a distribution given as `(quantile, value)` points, for example
    /// `[(0.0, 1.0), (0.5, 2.0), (0.9, 10.0), (1.0, 240.0)]`. Interpolates in log space between
    /// points, so long tails stay long.
    pub fn quantile(&mut self, points: &[(f64, f64)]) -> u64 {
        let u = self.unit();

        for pair in points.windows(2) {
            let ((q0, v0), (q1, v1)) = (pair[0], pair[1]);

            if u <= q1 {
                let t = if q1 > q0 { (u - q0) / (q1 - q0) } else { 0.0 };
                let value = (v0.ln() + t * (v1.ln() - v0.ln())).exp();

                return value.round() as u64;
            }
        }

        points[points.len() - 1].1.round() as u64
    }

    /// An index into `0..len` that favours low indexes, so a few values are popular.
    pub fn skewed_index(&mut self, len: usize) -> usize {
        let u = self.unit();

        ((u * u * len as f64) as usize).min(len.saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_gives_same_sequence() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);

        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn quantile_stays_within_bounds() {
        let mut rng = Rng::new(1);
        let points = [(0.0, 1.0), (0.5, 2.0), (0.9, 10.0), (1.0, 240.0)];

        for _ in 0..10_000 {
            let value = rng.quantile(&points);

            assert!((1..=240).contains(&value));
        }
    }

    #[test]
    fn quantile_median_is_close_to_target() {
        let mut rng = Rng::new(7);
        let points = [(0.0, 1.0), (0.5, 5.0), (0.9, 12.0), (1.0, 26.0)];

        let mut values: Vec<u64> = (0..10_001).map(|_| rng.quantile(&points)).collect();
        values.sort();

        assert!((4..=6).contains(&values[5_000]));
    }
}
