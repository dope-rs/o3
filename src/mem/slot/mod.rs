//! Single-value ownership in exclusively borrowed, uninitialized storage.

mod occupied;
pub use occupied::Occupied;
pub mod raw;

const _: () = {
    assert!(size_of::<Occupied<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Occupied<'_, ()>>>() == size_of::<usize>());
};
