use crate::{data::bytes::scan::sealed::backend, proof::range};

#[derive(Clone, Copy, Debug)]
pub struct Stops(pub(super) u64);

#[derive(Clone, Copy, Debug)]
pub struct Stop {
    stops: u64,
    bit: u32,
}

impl Stops {
    #[inline(always)]
    pub const fn first(self) -> Option<Stop> {
        match self.0 {
            0 => None,
            stops => Some(Stop {
                stops,
                bit: stops.trailing_zeros(),
            }),
        }
    }

    /// whether none of them is among the first `count`
    #[inline(always)]
    pub(super) const fn is_behind(self, count: usize) -> bool {
        self.0.trailing_zeros() as usize >= backend::STEP * count
    }

    #[inline(always)]
    pub const fn skip(self, count: range::Fitted<usize, range::Degree<16>>) -> Self {
        Self(self.0 & u64::MAX.unbounded_shl((backend::STEP * count.get()) as u32))
    }
}

impl Stop {
    #[inline(always)]
    pub const fn get(self) -> usize {
        self.bit as usize / backend::STEP
    }

    #[inline(always)]
    pub const fn skip<const N: usize>(self) -> Stops {
        const { assert!(0 < N && N < 16) }
        Stops(self.stops & (u64::MAX << (backend::STEP * N)) << self.bit)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fence {
    pub(super) stops: u64,
    pub(super) ends: u64,
}

impl Fence {
    #[inline(always)]
    pub const fn is_open(self) -> bool {
        self.stops == 0
    }

    #[inline(always)]
    pub const fn is_shut<const FROM: usize>(self) -> bool {
        const { assert!(FROM < 16) }
        let first = self.stops & self.stops.wrapping_neg();
        first & self.ends & (u64::MAX << (backend::STEP * FROM)) != 0
    }
}

const _: () = {
    assert!(size_of::<Stops>() == size_of::<u64>());
    assert!(size_of::<Fence>() == 2 * size_of::<u64>());
};
