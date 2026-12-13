use crate::depot::{
    self, map,
    queue::indexed::{Membership, exact, fifo::Plane},
};

mod sealed;

pub use sealed::Entry;

pub(in crate::depot::queue::indexed) struct Exclusive<E>(
    pub(in crate::depot::queue::indexed::fifo) E,
);

impl<'a, T: Copy + Eq, I: depot::raw::Compact> From<&'a mut exact::Entry<'_, T, I>>
    for Exclusive<Entry<'a, T>>
{
    fn from(entry: &'a mut exact::Entry<'_, T, I>) -> Self {
        Self(Entry {
            store: &entry.owner.store,
            index: entry.index,
        })
    }
}

impl<'a, T, P, const N: usize> Exclusive<Entry<'a, T, P, N>> {
    pub(in crate::depot::queue::indexed) fn classify<const Q: usize>(
        self,
    ) -> Membership<'a, T, P, N, Q> {
        if self.0.is_linked::<Q>() {
            map::Entry::Occupied(Plane(self.0))
        } else {
            map::Entry::Vacant(Plane(self.0))
        }
    }
}
