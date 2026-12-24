use crate::data::bytes::scan::sealed::backend;

/// where sixteen bytes leave a class
#[derive(Clone, Copy, Debug)]
pub struct Stops(pub(super) u64);

/// one such place, and those behind it
#[derive(Clone, Copy, Debug)]
pub struct Stop {
    stops: u64,
    bit: u32,
}

impl Stops {
    pub(in crate::data::bytes) const NONE: Self = Self(0);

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

    /// without those among the first `count`, fifteen at most
    #[inline(always)]
    pub(in crate::data::bytes) const fn from(self, count: usize) -> Self {
        Self(self.0 & (u64::MAX << (backend::STEP * count)))
    }

    /// whether none of them is among the first `count`
    #[inline(always)]
    pub(in crate::data::bytes) const fn is_behind(self, count: usize) -> bool {
        self.0.trailing_zeros() as usize >= backend::STEP * count
    }
}

impl Stop {
    pub const fn get(self) -> usize {
        self.bit as usize / backend::STEP
    }

    /// those behind a letter of several bytes at the front of `text`, if it is one and alone among its sixteen
    pub(in crate::data::bytes) fn alone(self, text: &[u8]) -> Option<Stops> {
        use crate::data::bytes::scan::sealed::utf8::letter;
        let size = text.len() - letter(text)?.len();
        let left = Stops(self.stops & (u64::MAX << (backend::STEP * size)) << self.bit);
        let is_alone = match left.first() {
            Some(next) => text[next.get() - self.get()].is_ascii(),
            None => self.get() + size <= 16,
        };
        is_alone.then_some(left)
    }

    #[inline(always)]
    pub const fn skip<const N: usize>(self) -> Stops {
        const { assert!(0 < N && N < 16) }
        Stops(self.stops & (u64::MAX << (backend::STEP * N)) << self.bit)
    }
}

/// whether sixteen bytes stay in a class, and whether a mark ends them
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
