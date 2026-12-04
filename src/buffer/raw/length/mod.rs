mod sealed;
pub(super) use sealed::Sealed;

pub trait Length: Sealed + Copy {
    const MAX: usize;
    const ZERO: Self;

    fn from_usize(value: usize) -> Self;
    fn into_usize(self) -> usize;

    fn truncate(&mut self, len: usize) {
        if len < self.into_usize() {
            *self = Self::from_usize(len);
        }
    }
}

impl Length for u8 {
    const MAX: usize = u8::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for u16 {
    const MAX: usize = u16::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for u32 {
    const MAX: usize = u32::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for usize {
    const MAX: usize = usize::MAX;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value
    }

    fn into_usize(self) -> usize {
        self
    }
}
