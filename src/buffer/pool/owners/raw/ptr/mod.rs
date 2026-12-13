use crate::buffer::pool::{
    self,
    owners::{Edge, Key, Plain, Resident},
    state,
};

mod sealed;

pub use sealed::Ptr;
pub(in crate::buffer) use sealed::Slot;
pub(in crate::buffer::pool) use sealed::{Block, Seed};

const _: () = {
    assert!(size_of::<Plain>() == 0);
    assert!(size_of::<Resident<'_>>() == size_of::<u32>());
    assert!(size_of::<Option<Edge>>() == size_of::<usize>());
    assert!(size_of::<Option<Edge<Plain, pool::Borrowed<'_>>>>() == size_of::<usize>());
    assert!(size_of::<Option<Edge<Resident<'_>>>>() == size_of::<usize>());
    assert!(size_of::<Slot>() == 8);
    assert!(size_of::<Slot<Resident<'static>>>() == 16);
    assert!(align_of::<Slot>() == 8);
    assert!(size_of::<Seed<Plain, state::Uninit>>() == size_of::<usize>());
    assert!(size_of::<(Ptr<Plain, ()>, Key)>() == 2 * size_of::<usize>());
    assert!(size_of::<(Ptr<Resident<'_>, ()>, Key)>() == 2 * size_of::<usize>());
    assert!(size_of::<Block<Plain<pool::Fixed<1, 1>>, state::Uninit>>() == 2 * size_of::<usize>());
    assert!(size_of::<Block<Plain<pool::Layout>, state::Uninit>>() == 2 * size_of::<usize>());
    assert!(size_of::<Block<Plain<pool::Width<1>>, state::Uninit>>() == 2 * size_of::<usize>());
    assert!(size_of::<Block<Resident<'_>, state::Uninit>>() == 2 * size_of::<usize>());
    assert!(size_of::<Ptr<Plain>>() == size_of::<usize>());
    assert!(size_of::<Ptr<Resident<'static>>>() == size_of::<usize>());
};
