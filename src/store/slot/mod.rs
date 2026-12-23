mod sealed;

pub use sealed::arrays::Ordinal;
pub use sealed::places::{Evict, Hollow, Occupy, Seated};

const _: () = {
    assert!(size_of::<Hollow<&mut Option<u64>>>() == 8);
    assert!(size_of::<Option<Seated<&mut Option<u64>>>>() == 8);
};
