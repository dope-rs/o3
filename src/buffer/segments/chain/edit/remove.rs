use std::num::NonZero;

use crate::{
    buffer,
    buffer::{
        segments::{
            Chain, Handle, Key, Nonempty, Plural, Shape, chain::sequence::OwnerSlot, handles,
        },
        storage::NonEmpty,
    },
    depot::arena::linked::{fifo::ends, slots},
    mem::rc,
};

pub(in crate::buffer::segments) struct Multi<'a, T, H: Handle<T>> {
    pub(in crate::buffer::segments) sequence: &'a mut Chain<T, H>,
    pub(in crate::buffer::segments) index: slots::Index,
}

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

    pub(in crate::buffer::segments::chain) fn discard_before(
        mut self,
        covered: usize,
    ) -> Option<(NonZero<usize>, usize)> {
        let (_, item) = self.front();
        let len = item.len();
        if covered < len.get() {
            return None;
        }
        let charge = (len, buffer::Residency::resident(item));
        drop(self.remove::<false>(Some(charge)));
        Some(charge)
    }

    /// An owned remainder takes its last item inline. A borrowed chain keeps that slot.
    #[inline(always)]
    pub(in crate::buffer::segments::chain) fn unlink<const INLINE_LAST: bool>(
        self,
    ) -> (OwnerSlot<'a, T>, Option<NonEmpty<T>>) {
        self.remove::<INLINE_LAST>(None)
    }

    #[inline(always)]
    fn remove<const INLINE_LAST: bool>(
        self,
        measured: Option<(NonZero<usize>, usize)>,
    ) -> (OwnerSlot<'a, T>, Option<NonEmpty<T>>) {
        let nodes = handles::nodes(&self.sequence.handle);
        let descs = handles::descriptors(&self.sequence.handle);
        // SAFETY: this head exclusively borrows the sequence owning this descriptor.
        let desc = unsafe { &mut *descs.value_ptr(self.index) };
        let head = desc.links.head_raw();
        let count = Plural(desc.totals.count);
        let rest = if count.raw() == 2 {
            let last = desc.links.tail_raw();
            self.sequence.key = if INLINE_LAST {
                Key::EMPTY
            } else {
                Key::single(last)
            };
            drop(unsafe { descs.detached(self.index) });
            if INLINE_LAST {
                Some(unsafe { nodes.take::<_, true>(last) })
            } else {
                None
            }
        } else {
            // SAFETY: dropping the head leaves at least two original nodes and the same tail.
            let (len, resident) = match measured {
                Some(charge) => charge,
                None => {
                    let item = unsafe { nodes.value(head) };
                    (item.len(), buffer::Residency::resident(item))
                }
            };
            desc.links =
                unsafe { ends::Exclusive::from_ends(nodes.next(head), desc.links.tail_raw()) };
            desc.totals.count = count.tail();
            desc.totals.len -= len.get();
            desc.totals.resident -= resident;
            None
        };
        (unsafe { nodes.detached(head) }, rest)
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
