mod sealed;

pub use sealed::arrays::Ordinal;
pub use sealed::lodge::Lodge;
pub use sealed::places::{Entry, Evict, Occupied, Vacant};

const _: () = {
    assert!(size_of::<Vacant<'_, u64>>() == 8);
    assert!(size_of::<Option<Occupied<'_, u64>>>() == 8);
};
