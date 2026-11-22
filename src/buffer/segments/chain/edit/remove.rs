use std::num::NonZero;

use crate::{
    buffer,
    buffer::{
        segments::{Chain, Handle, Key, Nonempty, Plural, Shape, handles},
        storage::NonEmpty,
    },
    depot::arena::linked::slots,
    mem::rc,
};

pub(in crate::buffer::segments) enum Remaining {
    Single,
    Multi,
}

pub(in crate::buffer::segments) struct Multi<'a, T, H: Handle<T>> {
    pub(in crate::buffer::segments) sequence: &'a mut Chain<T, H>,
    pub(in crate::buffer::segments) index: slots::Index,
}

type Removed<'a, T> = (
    slots::Live<NonEmpty<T>, &'a slots::Store<NonEmpty<T>>>,
    Remaining,
);

impl<'a, T: buffer::raw::Segment, H: Handle<T>> Multi<'a, T, H> {
    pub(in crate::buffer::segments) fn front(
        &mut self,
    ) -> (&mut handles::Descriptor, &mut NonEmpty<T>) {
        let handle = &self.sequence.handle;
        let nodes = handles::nodes(handle);
        let descs = handles::descriptors(handle);
        // SAFETY: Multi exclusively retains this live descriptor and its head
        // in distinct stores belonging to the same sequence.
        unsafe {
            let desc = &mut *descs.value_ptr(self.index);
            let owner = &mut *nodes.value_ptr(desc.links.head_raw());
            (desc, owner)
        }
    }

    #[inline(always)]
    pub(in crate::buffer::segments) fn take_front(mut self) -> (NonEmpty<T>, Remaining) {
        let (_, item) = self.front();
        let len = item.len().get();
        let resident = buffer::Residency::resident(item);
        let (owner, rest) = self.remove(len, resident);
        (owner.take().0, rest)
    }

    pub(in crate::buffer::segments::chain) fn discard_before(
        mut self,
        covered: usize,
    ) -> Option<(NonZero<usize>, usize)> {
        let (_, item) = self.front();
        let len = item.len();
        if covered < len.get() {
            return None;
        }
        let resident = buffer::Residency::resident(item);
        drop(self.remove(len.get(), resident));
        Some((len, resident))
    }

    #[inline(always)]
    fn remove(self, len: usize, resident: usize) -> Removed<'a, T> {
        let nodes = handles::nodes(&self.sequence.handle);
        let descs = handles::descriptors(&self.sequence.handle);
        // SAFETY: this head exclusively borrows the sequence owning this descriptor.
        let desc = unsafe { &mut *descs.value_ptr(self.index) };
        let head = desc.links.head_raw();
        unsafe { desc.links.unlink(nodes, head) };
        let owner = unsafe { nodes.detached(head) };
        let count = Plural(desc.totals.count);
        let rest = if count.raw() == 2 {
            let entry = unsafe { descs.detached(self.index) };
            self.sequence.key = Key::single(entry.get().links.head_raw());
            Remaining::Single
        } else {
            desc.totals.count = count.tail();
            desc.totals.len -= len;
            desc.totals.resident -= resident;
            Remaining::Multi
        };
        (owner, rest)
    }
}

impl<T: buffer::raw::Segment> Nonempty<T> {
    pub fn try_pop(self, limit: usize) -> Result<(T, Shape<T>), (rc::Error, Self)> {
        match self {
            Self::One(mut owner) => {
                let Some(tail) = owner.tail(limit) else {
                    return Ok((owner.into_storage(), Shape::Empty));
                };
                match tail.try_commit() {
                    Ok(head) => Ok((head, Shape::One(owner))),
                    Err(error) => Err((error, Self::One(owner))),
                }
            }
            Self::Many(owners) => {
                let (head, rest) = owners
                    .try_pop(limit)
                    .map_err(|(error, owners)| (error, Self::Many(owners)))?;
                Ok((head, rest.into_shape()))
            }
        }
    }
}
