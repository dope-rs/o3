use crate::proof::{outcome, range};
use std::{marker, num};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Degree<const N: usize> {}

impl<const N: usize> range::Decree for Degree<N> {}
impl<const N: usize> range::Clause for Degree<N> {
    const LOW: u64 = 0;
    const HIGH: u64 = N as u64;
}

impl<const N: usize> Degree<N> {
    pub const fn shift<const M: usize>(
        count: range::Fitted<usize, Degree<M>>,
    ) -> range::Fitted<num::NonZeroUsize, Self> {
        const { assert!(M < N) }
        range::Fitted {
            value: num::NonZeroUsize::MIN.saturating_add(count.value + (N - M - 1)),
            _clause: marker::PhantomData,
        }
    }

    pub const fn mask(input: usize) -> range::Fitted<usize, Self> {
        range::Fitted {
            value: input & N,
            _clause: marker::PhantomData,
        }
    }

    pub(crate) const fn ones(bits: u128) -> range::Fitted<u8, Self> {
        const { assert!(N <= u128::BITS as usize) }
        let low = bits & u128::MAX.unbounded_shr((u128::BITS as usize - N) as u32);
        range::Fitted {
            value: low.count_ones() as u8,
            _clause: marker::PhantomData,
        }
    }

    pub(crate) const fn ordinal<const PERIOD: usize, const STEP: usize>(
        input: usize,
    ) -> range::Fitted<num::NonZeroU8, Self> {
        const { assert!(N <= u8::MAX as usize && (PERIOD - 1) / STEP < N) }
        range::Fitted {
            value: num::NonZeroU8::MIN.saturating_add((input % PERIOD / STEP) as u8),
            _clause: marker::PhantomData,
        }
    }

    pub const fn remain(used: range::Fitted<usize, Self>) -> range::Fitted<usize, Self> {
        range::Fitted {
            value: N - used.value,
            _clause: marker::PhantomData,
        }
    }

    pub(crate) const fn short(
        len: usize,
    ) -> Result<(), outcome::Clipped<range::Fitted<usize, Self>>> {
        if len < N {
            Err(outcome::Clipped {
                rest: range::Fitted {
                    value: N - len,
                    _clause: marker::PhantomData,
                },
            })
        } else {
            Ok(())
        }
    }
}
