pub mod flatten;
use std::{iter, mem, num, ptr};

use segments::{Chain, assembly};

use crate::{
    buffer,
    buffer::{
        segments,
        segments::{Exact, Shape, chain::edit, handles, handles::Occupied},
        storage,
    },
    mem::{Rejected, rc},
};

/// A chain proved to contain at least two owners.
#[derive(Debug)]
#[repr(transparent)]
pub struct Many<T: buffer::raw::Segment>(pub(in crate::buffer::segments::chain) Chain<T>);

impl<T: buffer::raw::Segment> From<Many<T>> for Chain<T> {
    fn from(val: Many<T>) -> Self {
        val.0
    }
}

impl<T: buffer::raw::Segment> Many<T> {
    /// # Safety
    /// The chain owns a live multi-descriptor containing at least two owners.
    pub(in crate::buffer::segments) const unsafe fn new(chain: Chain<T>) -> Self {
        Self(chain)
    }

    pub const fn as_chain(&self) -> &Chain<T> {
        &self.0
    }

    pub fn len(&self) -> num::NonZero<usize> {
        // SAFETY: Many retains this live descriptor and at least two nonempty owners.
        unsafe { num::NonZero::new_unchecked(self.descriptor().totals.len) }
    }

    pub fn front(&self) -> &T {
        let head = self.descriptor().links.head_raw();
        // SAFETY: Many retains this descriptor's initialized head in its own node store.
        unsafe { handles::nodes(&self.0.handle).value(head) }.get_ref()
    }

    /// Moves at most one physical owner's prefix, preserving the remaining chain.
    pub fn try_pop(
        mut self,
        limit: usize,
    ) -> Result<(T, segments::Nonempty<T>), (rc::Error, Self)> {
        let mut edit = self.edit();
        let (desc, owner) = edit.front();
        let Some(tail) = owner.tail(limit) else {
            let (head, last) = edit.unlink::<true>();
            let owner = head.take().0.into_storage();
            let rest = match last {
                Some(owner) => segments::Nonempty::One(owner),
                None => segments::Nonempty::Many(self),
            };
            return Ok((owner, rest));
        };
        let prefix = match tail.try_commit() {
            Ok(result) => result,
            Err(error) => return Err((error, self)),
        };
        desc.totals.len -= limit;
        Ok((prefix, segments::Nonempty::Many(self)))
    }

    fn descriptor(&self) -> &handles::Descriptor {
        let sequence = &self.0;
        // SAFETY: Many retains the initialized descriptor selected by its exact multi key.
        unsafe { handles::descriptors(&sequence.handle).value(sequence.key.multi_index()) }
    }

    pub(in crate::buffer::segments::chain) fn edit(
        &mut self,
    ) -> edit::Multi<'_, T, segments::Pool<T>> {
        let sequence = &mut self.0;
        // SAFETY: Many exclusively retains this multi key and at least two initialized items.
        let index = unsafe { sequence.key.multi_index() };
        edit::Multi { sequence, index }
    }

    /// # Safety
    /// On success the caller must retire the input slot without dropping its former owner.
    /// On error the slot and this chain are unchanged.
    unsafe fn try_move_one<const FRONT: bool>(
        &mut self,
        item: &mut storage::NonEmpty<T>,
    ) -> Result<(), assembly::Error> {
        let mut edit = self.edit();
        let prior = Occupied::Multi(edit.index);
        // SAFETY: the exclusive edit retains this descriptor through admission and publication.
        match unsafe { edit.sequence.try_growth_at(Some(&prior), item) } {
            Ok(growth) => unsafe {
                let handle = &edit.sequence.handle;
                let desc = &mut *handles::descriptors(handle).value_ptr(edit.index);
                desc.links
                    .move_one::<FRONT, _>(handles::nodes(handle), item);
                desc.totals = growth;
            },
            Err(error) => {
                let exact = error.try_reserve()?;
                // SAFETY: the fresh pool admits both unchanged parts. Only infallible moves follow.
                unsafe {
                    let item = ptr::read(item);
                    let joined = if FRONT {
                        exact.join(item, &mut edit)
                    } else {
                        exact.join(&mut edit, item)
                    };
                    mem::replace(edit.sequence, joined.into()).release_empty();
                }
            }
        }
        Ok(())
    }
}

impl<T: buffer::raw::Segment> Shape<T> {
    pub fn pop_front(&mut self) -> Option<T> {
        Some(match self {
            Self::Empty => return None,
            Self::One(owner) => {
                // SAFETY: the exclusive matched slot transfers its sole owner
                // and becomes empty before that owner can escape.
                let owner = unsafe { ptr::read(owner) };
                unsafe { ptr::write(self, Self::Empty) };
                owner.into_storage()
            }
            Self::Many(owners) => {
                let (head, last) = owners.edit().unlink::<true>();
                let owner = head.take().0.into_storage();
                if let Some(last) = last {
                    // unlink retired this descriptor and both original nodes.
                    // Drop releases only its now-empty pool edge before publication.
                    *self = Self::One(last);
                }
                owner
            }
        })
    }

    /// Appends one admitted owner. Rejection preserves both inputs.
    #[inline]
    pub fn try_insert(
        &mut self,
        item: storage::NonEmpty<T>,
    ) -> Result<(), Rejected<storage::NonEmpty<T>, assembly::Error>> {
        self.insert_one(item)
    }

    fn insert_one<R: From<storage::NonEmpty<T>>>(
        &mut self,
        item: storage::NonEmpty<T>,
    ) -> Result<(), Rejected<R, assembly::Error>> {
        match self {
            Self::Empty => *self = Self::One(item),
            Self::One(first) => {
                let exact = match Exact::try_pair(first, &item) {
                    Ok(exact) => exact,
                    Err(error) => return Err(Rejected::new(item.into(), error)),
                };
                // SAFETY: all fallible work is complete. Transfer the inline owner once and
                // overwrite its slot without dropping it after the infallible node publication.
                let joined = unsafe { exact.join(ptr::read(first), item) };
                unsafe { ptr::write(self, Self::Many(joined)) };
            }
            Self::Many(chain) => {
                let mut item = mem::ManuallyDrop::new(item);
                // SAFETY: success consumes the slot. On failure it still owns the original input.
                if let Err(error) = unsafe { chain.try_move_one::<false>(&mut item) } {
                    return Err(Rejected::new(
                        mem::ManuallyDrop::into_inner(item).into(),
                        error,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Appends in order. Rejection preserves this shape and returns the incoming owners.
    pub fn try_append(&mut self, source: Self) -> Result<(), Rejected<Self, assembly::Error>> {
        let mut right = match source {
            Self::Empty => return Ok(()),
            Self::One(item) => return self.insert_one(item),
            Self::Many(chain) => chain,
        };
        match self {
            Self::Empty => *self = Self::Many(right),
            Self::One(item) => {
                // SAFETY: overwrite the transferred inline slot immediately upon success.
                if let Err(error) = unsafe { right.try_move_one::<true>(item) } {
                    return Err(Rejected::new(Self::Many(right), error));
                }
                unsafe { ptr::write(self, Self::Many(right)) };
            }
            Self::Many(left) => {
                let same = left.as_chain().is_same(right.as_chain());
                // SAFETY: the edits retain the two compared pools and their live descriptors.
                let emptied =
                    match unsafe { Chain::<T>::join_from::<true>(same, left.edit(), right.edit()) }
                    {
                        Ok(edit::Joined::Target) => right,
                        Ok(edit::Joined::Source) => mem::replace(left, right),
                        Err(error) => match error.try_reserve() {
                            Ok(exact) => {
                                // SAFETY: both original partitions survived rejection and fit the fresh pool.
                                let joined =
                                    unsafe { exact.join(&mut left.edit(), &mut right.edit()) };
                                unsafe { mem::replace(left, joined).0.release_empty() };
                                right
                            }
                            Err(error) => return Err(Rejected::new(Self::Many(right), error)),
                        },
                    };
                // SAFETY: every node and descriptor previously owned by this handle was transferred.
                unsafe { emptied.0.release_empty() };
            }
        }
        Ok(())
    }
}

// SAFETY: this borrow retains at least two owners and their exact checked totals.
unsafe impl<T: buffer::raw::Segment> buffer::raw::Sequence<T> for &Many<T> {
    type Error = rc::Error;
    fn totals(&self) -> &segments::Totals {
        &self.descriptor().totals
    }
    fn owners(&self) -> impl Iterator<Item = Result<storage::NonEmpty<T>, Self::Error>> {
        let mut owners = self.0.segments();
        iter::from_fn(move || owners.next_item()).map(storage::NonEmpty::try_clone)
    }
}

const _: () = {
    assert!(mem::size_of::<Many<storage::Shared>>() == mem::size_of::<Chain<storage::Shared>>());
    assert!(mem::align_of::<Many<storage::Shared>>() == mem::align_of::<Chain<storage::Shared>>());
};
