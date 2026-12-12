use crate::buffer::pool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Width<const CAPACITY: usize>(pub(super) u32);

impl<const CAPACITY: usize> Width<CAPACITY> {
    pub const fn new(slots: usize) -> Result<Self, pool::LayoutError> {
        if !pool::Layout::fits_count(slots) {
            return Err(pool::LayoutError::SlotsTooLarge);
        }
        match pool::Layout::try_capacity(
            slots as u32,
            pool::Fixed::<0, CAPACITY>::LAYOUT.capacity(),
        ) {
            Ok(layout) => Ok(Self(layout.slots())),
            Err(error) => Err(error),
        }
    }

    pub const fn slots(self) -> u32 {
        self.0
    }
}

const _: () = assert!(size_of::<Width<1>>() == size_of::<u32>());
