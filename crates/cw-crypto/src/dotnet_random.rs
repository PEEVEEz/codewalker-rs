//! Exact port of the legacy .NET `System.Random(int seed)` generator
//! (Knuth subtractive generator, `Net5CompatSeedImpl` in .NET 5+).
//!
//! CodeWalker uses it to derive the whitening streams applied to `magic.dat`,
//! so the output must match bit for bit.

const MBIG: i32 = i32::MAX;
const MSEED: i32 = 161_803_398;

/// .NET `System.Random` seeded with an explicit seed.
#[derive(Clone)]
pub struct DotNetRandom {
    inext: usize,
    inextp: usize,
    seed_array: [i32; 56],
}

impl DotNetRandom {
    /// `new Random(seed)`.
    pub fn new(seed: i32) -> Self {
        let mut sa = [0i32; 56];
        let subtraction = if seed == i32::MIN {
            i32::MAX
        } else {
            seed.abs()
        };
        let mut mj = MSEED - subtraction;
        sa[55] = mj;
        let mut mk: i32 = 1;
        for i in 1..55usize {
            let ii = (21 * i) % 55;
            sa[ii] = mk;
            mk = mj - mk;
            if mk < 0 {
                mk = mk.wrapping_add(MBIG);
            }
            mj = sa[ii];
        }
        for _ in 1..5 {
            for i in 1..56usize {
                sa[i] = sa[i].wrapping_sub(sa[1 + (i + 30) % 55]);
                if sa[i] < 0 {
                    sa[i] = sa[i].wrapping_add(MBIG);
                }
            }
        }
        Self {
            inext: 0,
            inextp: 21,
            seed_array: sa,
        }
    }

    /// `InternalSample()`: a non-negative value below `i32::MAX`.
    pub fn internal_sample(&mut self) -> i32 {
        let mut loc_inext = self.inext;
        let mut loc_inextp = self.inextp;
        loc_inext += 1;
        if loc_inext >= 56 {
            loc_inext = 1;
        }
        loc_inextp += 1;
        if loc_inextp >= 56 {
            loc_inextp = 1;
        }
        let mut ret = self.seed_array[loc_inext].wrapping_sub(self.seed_array[loc_inextp]);
        if ret == MBIG {
            ret -= 1;
        }
        if ret < 0 {
            ret = ret.wrapping_add(MBIG);
        }
        self.seed_array[loc_inext] = ret;
        self.inext = loc_inext;
        self.inextp = loc_inextp;
        ret
    }

    /// `Next()`.
    pub fn next_i32(&mut self) -> i32 {
        self.internal_sample()
    }

    /// `NextBytes(buffer)`: `(byte)InternalSample()` for every byte.
    pub fn next_bytes(&mut self, buffer: &mut [u8]) {
        for b in buffer {
            *b = self.internal_sample() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(DotNetRandom::new(0).next_i32(), 1_559_595_546);
        assert_eq!(DotNetRandom::new(42).next_i32(), 1_434_747_710);
        assert_eq!(DotNetRandom::new(1).next_i32(), 534_011_718);
        assert_eq!(DotNetRandom::new(123).next_i32(), 2_114_319_875);
    }

    #[test]
    fn negative_and_min_seed() {
        // abs() handling: -5 behaves like 5, int.MinValue like int.MaxValue.
        assert_eq!(
            DotNetRandom::new(-5).next_i32(),
            DotNetRandom::new(5).next_i32()
        );
        assert_eq!(
            DotNetRandom::new(i32::MIN).next_i32(),
            DotNetRandom::new(i32::MAX).next_i32()
        );
    }

    #[test]
    fn next_bytes_matches_samples() {
        let mut a = DotNetRandom::new(7);
        let mut b = DotNetRandom::new(7);
        let mut buf = [0u8; 16];
        a.next_bytes(&mut buf);
        for x in buf {
            assert_eq!(x, b.next_i32() as u8);
        }
    }
}
