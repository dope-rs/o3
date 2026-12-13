use crate::depot::queue::{
    indexed::fifo::{self, Plane},
    links,
};

pub struct Lane<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>(
    pub(in crate::depot::queue::indexed::fifo) &'a fifo::raw::Store<T, P, N, C>,
);

impl<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>
    Lane<'a, T, P, N, C, Q>
{
    pub fn head(&self) -> Option<fifo::raw::Entry<'a, T, P, N, C>> {
        Some(fifo::raw::Entry {
            store: self.0,
            index: self.0.chain::<Q>().first()?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.chain::<Q>().is_empty()
    }

    pub fn next(&self) -> Option<(fifo::raw::Entry<'a, T, P, N, C>, T)> {
        let (vacant, value) = Plane::<_, _, N, Q, true, true, C>(self.head()?).remove();
        Some((vacant.0, value))
    }
}

type Selected<'a, P, const N: usize, const Q: usize> =
    (links::Index, &'a P, Plane<'a, (), P, N, Q, true, true>);

impl<'a, P, const N: usize, const Q: usize> Lane<'a, (), P, N, u32, Q> {
    pub fn len(&self) -> usize {
        self.0.chain::<Q>().len()
    }

    pub(in crate::depot) fn selected(
        store: &'a mut fifo::raw::Store<(), P, N>,
    ) -> Option<Selected<'a, P, N, Q>> {
        let head = store.queue::<Q>().head()?;
        Some((head.position(), head.state(), Plane(head)))
    }
}

impl<'a, T: Copy, P, const N: usize, C: crate::depot::raw::ChainCount, const Q: usize>
    Lane<'a, T, P, N, C, Q>
{
    pub fn front(&self) -> Option<T> {
        Some(Plane::<_, _, N, Q, true, true, C>(self.head()?).copy())
    }
}

impl<'a, T: Copy, P, const N: usize, const Q: usize> Lane<'a, T, P, N, (), Q> {
    pub fn pop_front(&self) -> Option<(usize, &'a P, T)> {
        let (head, value) = self.next()?;
        Some((head.index(), head.state(), value))
    }
}
