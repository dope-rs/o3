use crate::buffer::pool;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fixed<const SLOTS: usize, const CAPACITY: usize>(());

impl<const SLOTS: usize, const CAPACITY: usize> Fixed<SLOTS, CAPACITY> {
    const ADMITTED: (Self, pool::Layout) = (
        Self(()),
        const {
            match pool::Layout::new(SLOTS, CAPACITY) {
                Ok(layout) => layout,
                Err(_) => panic!("layout"),
            }
        },
    );

    pub const LAYOUT: pool::Layout = Self::ADMITTED.1;

    #[must_use]
    pub const fn new() -> Self {
        Self::ADMITTED.0
    }
}

const _: () = assert!(size_of::<Fixed<1, 1>>() == 0);

impl<const SLOTS: usize, const CAPACITY: usize> Default for Fixed<SLOTS, CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}
