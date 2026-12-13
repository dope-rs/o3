use crate::depot::{
    self,
    queue::{
        indexed::{
            Live,
            slab::{Slab, Slot},
        },
        links,
    },
};

unsafe impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
> depot::raw::Project<links::Index, H> for &'a mut Slab<T, Tag, MAX, H, N, C>
{
    type Output = Slot<'a, T, Tag, MAX, H, N, C>;

    fn project(live: Live<Self, links::Index, H>) -> Self::Output {
        let (core, index) = live.into_inner();
        Slot { core, index }
    }
}

unsafe impl<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
> depot::raw::Project<links::Index, H> for &'a Slab<T, Tag, MAX, H, N, C>
{
    type Output = &'a T;

    fn project(live: Live<Self, links::Index, H>) -> Self::Output {
        let (core, index) = live.into_inner();
        unsafe { (&*core.block.value(index)).assume_init_ref() }
    }
}
