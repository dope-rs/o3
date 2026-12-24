use crate::proof::{self, outcome, range};
use std::num;

type Key<const N: usize> = range::Fitted<num::NonZeroU8, range::Degree<N>>;

/// some of the numbers 1 to `N`, in `W` bytes
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitset<const W: usize, const N: usize>([u8; W]);

const fn low(end: usize) -> u128 {
    u128::MAX.unbounded_shr((128 - end) as u32)
}

const fn pack<const W: usize, const N: usize>(bits: u128) -> Bitset<W, N> {
    const { assert!(W.is_power_of_two() && W <= 16 && N <= W * 8) }
    let mut bytes = [0; W];
    bytes.copy_from_slice(bits.to_le_bytes().split_at(W).0);
    Bitset(bytes)
}

const fn bits<const W: usize, const N: usize>(word: Bitset<W, N>) -> u128 {
    let mut bytes = [0; 16];
    bytes.split_at_mut(W).0.copy_from_slice(&word.0);
    u128::from_le_bytes(bytes)
}

impl<const W: usize, const N: usize> proof::Primal for Bitset<W, N> {
    const BLANK: Self = pack(0);
}

impl<const W: usize, const N: usize> Bitset<W, N> {
    pub const ALL: Self = pack(low(N));

    pub const fn one(key: Key<N>) -> Self {
        pack(1 << (key.get().get() - 1))
    }

    pub const fn prefix(count: range::Fitted<u8, range::Degree<N>>) -> Self {
        pack(low(count.get() as usize))
    }

    pub const fn is_empty(self) -> bool {
        bits(self) == 0
    }

    pub const fn count(self) -> range::Fitted<u8, range::Degree<N>> {
        range::Degree::ones(bits(self))
    }

    pub const fn union(self, other: Self) -> Self {
        pack(bits(self) | bits(other))
    }

    pub const fn common(self, other: Self) -> Self {
        pack(bits(self) & bits(other))
    }

    pub const fn without(self, other: Self) -> Self {
        pack(bits(self) & !bits(other))
    }

    pub const fn contains(self, key: Key<N>) -> bool {
        !self.common(Self::one(key)).is_empty()
    }

    pub fn insert(&mut self, key: Key<N>) -> Result<(), outcome::Alike> {
        let more = self.union(Self::one(key));
        if more == *self {
            return Err(outcome::Alike);
        }
        *self = more;
        Ok(())
    }

    pub fn split_first(self) -> Option<(Key<N>, Self)> {
        let word = bits(self);
        let first = range::Fitted::try_new(word.trailing_zeros() + 1).ok()?;
        Some((first, pack(word & (word - 1))))
    }
}

const _: () = {
    assert!(size_of::<Bitset<2, 9>>() == 2);
    assert!(size_of::<Option<(Key<64>, Bitset<8, 64>)>>() == 9);
};
