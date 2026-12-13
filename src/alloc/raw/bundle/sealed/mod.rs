use std::{alloc::Layout, marker, ptr};

use crate::alloc::{self, Exhausted, Overflow, array};

pub(in crate::alloc::raw) use tail::Tail;

mod tail;

#[repr(C)]
pub struct Bundle<S> {
    layout: Layout,
    fields: S,
}

pub struct Fields<'a, S> {
    fields: &'a S,
    pointer: ptr::NonNull<u8>,
}

impl Bundle<()> {
    /// Checks the complete field sequence declared by a shape without creating
    /// an instance that would already claim its allocation is representable.
    pub const fn try_layout<S: alloc::raw::Shape + ?Sized>(
        len: usize,
        tail_len: usize,
    ) -> Result<Layout, Overflow> {
        let layout = match alloc::raw::Layout::<S::Root>::try_layout(len) {
            Ok(layout) => layout,
            Err(error) => return Err(error),
        };
        let layout = match alloc::raw::Layout::<S::Tail>::try_extend(layout, tail_len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        let layout = match alloc::raw::Layout::<S::Extra>::try_extend(layout, len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        let layout = match alloc::raw::Layout::<S::Last>::try_extend(layout, len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        Ok(layout.pad_to_align())
    }

    pub(crate) const fn root<T>() -> Bundle<alloc::raw::Layout<T>> {
        Bundle {
            layout: Layout::new::<T>(),
            fields: alloc::raw::Layout::ROOT,
        }
    }

    pub(crate) fn from_plan<T, E: alloc::raw::Extent>(
        plan: &array::Plan<T, E>,
    ) -> Bundle<alloc::raw::Layout<T>> {
        Bundle {
            layout: plan.layout(),
            fields: alloc::raw::Layout::ROOT,
        }
    }
}

impl<S> Bundle<S> {
    pub(crate) const fn layout(&self) -> Layout {
        self.layout.pad_to_align()
    }

    /// Allocates these exact fields and retains their layout for raw projection.
    pub fn try_allocate(&self) -> Result<Fields<'_, S>, Exhausted> {
        Ok(Fields {
            fields: &self.fields,
            pointer: alloc::raw::Layout::try_allocate(self.layout())?,
        })
    }

    /// # Safety
    /// `pointer` identifies a live allocation made with this exact bundle.
    /// No owner or field projection may access the allocation after this call.
    pub unsafe fn deallocate(&self, pointer: ptr::NonNull<u8>) {
        unsafe { alloc::raw::Layout::deallocate(self.layout(), pointer) }
    }

    pub fn try_tail<T>(self, len: usize) -> Result<Bundle<alloc::raw::Tail<S, T>>, Overflow> {
        let tail = alloc::raw::Layout::<T>::try_extend(self.layout, len)?;
        Ok(self.extend(tail))
    }

    /// # Safety
    /// The caller carries a nominal proof that this exact extension fits.
    pub unsafe fn tail<T>(self, len: usize) -> Bundle<alloc::raw::Tail<S, T>> {
        // SAFETY: the nominal proof covers this exact array extension.
        let tail = unsafe { alloc::raw::Layout::<T>::extend(self.layout, len) };
        self.extend(tail)
    }

    fn extend<T>(self, (layout, offset): (Layout, usize)) -> Bundle<alloc::raw::Tail<S, T>> {
        Bundle {
            layout,
            fields: alloc::raw::Tail {
                prior: self.fields,
                offset,
                value: marker::PhantomData,
            },
        }
    }
}

impl<T> Fields<'_, alloc::raw::Layout<T>> {
    pub const fn root(self) -> ptr::NonNull<T> {
        self.pointer.cast()
    }
}

impl<'a, S, T> Fields<'a, alloc::raw::Tail<S, T>> {
    pub fn tail(self) -> ptr::NonNull<T> {
        // SAFETY: this allocation was made from the retained field sequence;
        // its admitted offset stays within the allocation and is aligned for T.
        unsafe { self.pointer.add(self.fields.offset) }.cast()
    }

    pub const fn prior(self) -> Fields<'a, S> {
        Fields {
            fields: &self.fields.prior,
            pointer: self.pointer,
        }
    }
}

impl<S> Clone for Fields<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Fields<'_, S> {}
