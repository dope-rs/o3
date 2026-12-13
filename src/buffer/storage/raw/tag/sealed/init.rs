use std::{mem::ManuallyDrop, num::NonZero, slice};

use crate::{
    buffer::{self, resident, storage, storage::alloc, write::consume},
    mem::{self, rc},
};

/// One allocation whose complete data region is initialized.
#[derive(Debug)]
#[repr(transparent)]
pub(in crate::buffer) struct Init<P: buffer::raw::Policy = ()>(buffer::raw::Heap<P>);

/// One complete allocation, with its plain or resident policy encoded in bit zero.
#[derive(Debug)]
#[repr(transparent)]
pub(in crate::buffer) struct Complete<'d>(super::Root<resident::Budget<'d>, true>);

impl<P: buffer::raw::Policy> Init<P> {
    pub(in crate::buffer) fn try_copy(
        input: buffer::raw::Input<impl buffer::raw::Transfer, NonZero<u32>>,
        seed: P,
    ) -> Result<Self, alloc::Error<P::Failure>> {
        let (sources, capacity) = input.into_parts();
        let mut heap = buffer::raw::Heap::try_new(seed, capacity)?;
        // SAFETY: the admitted source bytes initialize this exact destination.
        unsafe { sources.copy_to(heap.as_mut_ptr().cast()) };
        Ok(Self(heap))
    }

    pub(in crate::buffer) fn try_full(
        owner: storage::Owned<P>,
    ) -> Result<Option<Self>, consume::Error> {
        consume::Error::check(owner.capacity(), owner.len())?;
        Ok(owner.allocation.map(Self))
    }

    pub(in crate::buffer) fn as_slice(&self) -> &[u8] {
        // SAFETY: construction proves the complete allocation is initialized,
        // and this owner keeps the header and data live for the borrow.
        unsafe { slice::from_raw_parts(self.0.as_ptr().cast(), self.0.capacity().get() as usize) }
    }

    pub(in crate::buffer) fn into_owned(self) -> storage::Owned<P> {
        storage::Owned {
            len: self.0.capacity().get(),
            allocation: Some(self.0),
        }
    }

    pub(in crate::buffer) fn into_buf(
        self,
    ) -> storage::Shared<mem::raw::Owner<buffer::raw::Header<P>>> {
        let len = self.0.capacity().get();
        // SAFETY: Init transfers its fully initialized extent with its original owner.
        unsafe { buffer::raw::Header::into_range(self.0.into_shared(), 0, len) }
    }
}

impl Init<()> {
    pub(in crate::buffer) fn bind<'d>(self) -> Complete<'d> {
        Complete(unsafe { super::Root::new(self.0.into_shared().into_raw(), 0) })
    }
}

impl<'d> Init<resident::Budget<'d>> {
    pub(in crate::buffer) fn bind(self) -> Complete<'d> {
        Complete(unsafe { super::Root::new(self.0.into_shared().into_raw(), super::RESIDENT) })
    }
}

impl<'d> Complete<'d> {
    pub(in crate::buffer) fn as_slice(&self) -> &[u8] {
        let pointer = self.0.untag();
        let bytes = if self.0.is_tagged(super::RESIDENT) {
            unsafe { buffer::raw::Header::<resident::Budget<'d>>::slice(pointer.cast()) }
        } else {
            unsafe { buffer::raw::Header::<()>::slice(pointer.cast()) }
        };
        // SAFETY: this owner borrow keeps the complete initialized region live.
        unsafe { bytes.as_ref() }
    }

    pub(in crate::buffer) fn into_buf(self) -> storage::Shared<resident::State<'d>> {
        let this = ManuallyDrop::new(self);
        let pointer = this.0.untag();
        // SAFETY: the tag identifies the exact retained header. Its entire allocation
        // is initialized. Each arm consumes the single edge into its final owner.
        unsafe {
            let (bytes, owner) = if this.0.is_tagged(super::RESIDENT) {
                let header = pointer.cast::<buffer::raw::Header<resident::Budget<'d>>>();
                (
                    buffer::raw::Header::slice(header),
                    resident::Kind::Resident(mem::raw::Owner::from_raw(header)),
                )
            } else {
                let header = pointer.cast::<buffer::raw::Header<()>>();
                (
                    buffer::raw::Header::slice(header),
                    resident::Kind::Owned(storage::raw::Tag::allocation(
                        mem::raw::Owner::from_raw(header),
                    )),
                )
            };
            storage::raw::Extent(bytes).bind(resident::State(owner))
        }
    }

    pub(in crate::buffer) fn bytes(&self) -> usize {
        let prefix = self.0.untag().cast::<storage::raw::Prefix<NonZero<u32>>>();
        // SAFETY: both complete allocation policies begin with a live Prefix.
        unsafe { prefix.as_ref() }.word().get() as usize
    }

    pub(in crate::buffer) fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}

const _: () = {
    assert!(size_of::<Init>() == size_of::<usize>());
    assert!(align_of::<buffer::raw::Header<()>>() > 1);
    assert!(align_of::<buffer::raw::Header<resident::Budget<'static>>>() > 1);
    assert!(size_of::<Complete<'static>>() == size_of::<usize>());
    assert!(size_of::<Option<Complete<'static>>>() == size_of::<usize>());
};

impl TryFrom<storage::NonEmpty<&[u8]>> for Init {
    type Error = storage::AllocError;

    fn try_from(source: storage::NonEmpty<&[u8]>) -> Result<Self, Self::Error> {
        buffer::raw::Input::from(source).try_bytes()
    }
}
