use std::{
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit, offset_of, take},
    num::NonZero,
    ptr, slice, vec,
};

use crate::{
    buffer::{self, pool::owners, resident, storage, storage::alloc, write::consume},
    mem::{self, rc},
};

const RESIDENT: usize = 1;
const VECTOR: usize = 2;
const POOL: usize = 4;

#[derive(Debug)]
#[repr(transparent)]
pub(super) struct Sealed<P: buffer::raw::Policy, const FULL: bool> {
    pointer: ptr::NonNull<()>,
    ownership: PhantomData<Init<P>>,
}

impl<P: buffer::raw::Policy, const FULL: bool> Sealed<P, FULL> {
    unsafe fn new<T>(pointer: ptr::NonNull<T>, tag: usize) -> Self {
        Self {
            pointer: pointer.cast().map_addr(|address| address | tag),
            ownership: PhantomData,
        }
    }

    fn is_tagged(&self, bit: usize) -> bool {
        self.pointer.addr().get() & bit != 0
    }

    fn untag(&self) -> ptr::NonNull<()> {
        let mask = if FULL { 1 } else { 7 };
        // SAFETY: every constructor retains an aligned, non-null backing address.
        self.pointer
            .map_addr(|address| unsafe { NonZero::new_unchecked(address.get() & !mask) })
    }

    pub(super) fn try_clone(&self) -> Result<Self, rc::Error> {
        // SAFETY: this owner keeps its exact count live during admission.
        unsafe { mem::raw::Edge::try_retain(self) }?;
        Ok(Self { ..*self })
    }
}

unsafe impl<P: buffer::raw::Policy, const FULL: bool> mem::raw::Edge for Sealed<P, FULL> {
    fn count(&self) -> &mem::raw::Count {
        // SAFETY: the source edge keeps its initialized first field live.
        unsafe { self.untag().cast().as_ref() }
    }
}

impl<P: buffer::raw::Policy, const FULL: bool> Drop for Sealed<P, FULL> {
    fn drop(&mut self) {
        use mem::raw::{Edge, Target};

        // SAFETY: Drop consumes this exact live backing edge once.
        if unsafe { self.release() } != rc::Release::Last {
            return;
        }
        let pointer = self.untag();
        // SAFETY: Last transfers the exact tagged backing to its finalizer.
        unsafe {
            if FULL && self.is_tagged(RESIDENT) {
                buffer::raw::Header::<P>::destroy(pointer.cast());
            } else if !FULL && self.is_tagged(VECTOR) {
                drop(Box::from_raw(pointer.cast::<Header>().as_ptr()));
            } else if !FULL && self.is_tagged(POOL) {
                owners::raw::Slot::<owners::Plain>::destroy(pointer.cast());
            } else {
                buffer::raw::Header::<()>::destroy(pointer.cast());
            }
        }
    }
}

#[repr(C, align(8))]
struct Header {
    refs: mem::raw::Count,
    buf: Box<[MaybeUninit<u8>]>,
}

/// One compact plain backing edge retaining its original root mode.
#[derive(Debug)]
#[repr(transparent)]
pub struct Tag(pub(super) Sealed<(), false>);

impl Tag {
    pub(in crate::buffer) fn allocation(owner: mem::raw::Owner<buffer::raw::Header<()>>) -> Self {
        Self(unsafe { Sealed::new(owner.into_raw(), 0) })
    }

    pub(in crate::buffer) fn pool<L, M>(owner: owners::Edge<owners::Plain<L>, M>) -> Self
    where
        owners::Plain<L>: buffer::raw::Backing,
    {
        Self(unsafe { Sealed::new(owner.into_raw(), POOL) })
    }

    pub(in crate::buffer) fn try_vec<V: Default + Into<vec::Vec<u8>>>(
        source: &mut V,
    ) -> Result<storage::Shared, crate::alloc::Exhausted> {
        let slot = crate::alloc::Global.try_box(MaybeUninit::uninit())?;
        let (bytes, len, capacity) = take(source).into().into_raw_parts();
        let header = Box::leak(slot).write(Header {
            refs: mem::raw::Count::one(),
            // SAFETY: the vector transfers the complete allocation, including its spare capacity.
            buf: unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(bytes.cast(), capacity)) },
        });
        // SAFETY: this new vector edge owns the header and its initialized prefix.
        unsafe {
            let extent = storage::raw::Extent::new(ptr::NonNull::from(&*header.buf).cast(), len);
            Ok(extent.bind(Some(Self(Sealed::new(ptr::NonNull::from(header), VECTOR)))))
        }
    }

    pub(in crate::buffer) fn bytes(&self) -> usize {
        let pointer = self.0.untag();
        if self.0.is_tagged(VECTOR) {
            unsafe { pointer.cast::<Header>().as_ref() }.buf.len()
        } else if self.0.is_tagged(POOL) {
            unsafe { owners::raw::Slot::<owners::Plain>::capacity(pointer.cast()) }.get() as usize
        } else {
            unsafe { pointer.cast::<buffer::raw::Header<()>>().as_ref() }
                .capacity()
                .get() as usize
        }
    }
}

impl buffer::Residency for Option<Tag> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, Tag::bytes)
    }
}

/// One allocation whose complete data region is initialized.
#[derive(Debug)]
#[repr(transparent)]
pub(in crate::buffer) struct Init<P: buffer::raw::Policy = ()>(buffer::raw::Heap<P>);

/// One complete allocation, with its plain or resident policy encoded in bit zero.
#[derive(Debug)]
#[repr(transparent)]
pub(in crate::buffer) struct Complete<'d>(Sealed<resident::Budget<'d>, true>);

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
        Complete(unsafe { Sealed::new(self.0.into_shared().into_raw(), 0) })
    }
}

impl<'d> Init<resident::Budget<'d>> {
    pub(in crate::buffer) fn bind(self) -> Complete<'d> {
        Complete(unsafe { Sealed::new(self.0.into_shared().into_raw(), RESIDENT) })
    }
}

impl<'d> Complete<'d> {
    pub(in crate::buffer) fn as_slice(&self) -> &[u8] {
        let pointer = self.0.untag();
        let bytes = if self.0.is_tagged(RESIDENT) {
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
            let (bytes, owner) = if this.0.is_tagged(RESIDENT) {
                let header = pointer.cast::<buffer::raw::Header<resident::Budget<'d>>>();
                (
                    buffer::raw::Header::slice(header),
                    resident::Kind::Resident(mem::raw::Owner::from_raw(header)),
                )
            } else {
                let header = pointer.cast::<buffer::raw::Header<()>>();
                (
                    buffer::raw::Header::slice(header),
                    resident::Kind::Owned(Tag::allocation(mem::raw::Owner::from_raw(header))),
                )
            };
            storage::raw::Extent(bytes).bind(resident::State(owner))
        }
    }

    pub(in crate::buffer) fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}

impl TryFrom<storage::NonEmpty<&[u8]>> for Init {
    type Error = storage::AllocError;

    fn try_from(source: storage::NonEmpty<&[u8]>) -> Result<Self, Self::Error> {
        buffer::raw::Input::from(source).try_bytes()
    }
}

const _: () = {
    assert!(align_of::<buffer::raw::Header<()>>() >= 8);
    assert!(align_of::<storage::raw::Prefix>() >= 8);
    assert!(size_of::<Tag>() == size_of::<usize>());
    assert!(size_of::<Option<Tag>>() == size_of::<usize>());
    assert!(size_of::<Header>() == 3 * size_of::<usize>());
    assert!(align_of::<Header>() >= 8);
    assert!(offset_of!(Header, refs) == 0);
    assert!(size_of::<Init>() == size_of::<usize>());
    assert!(align_of::<buffer::raw::Header<resident::Budget<'static>>>() > 1);
    assert!(size_of::<Complete<'static>>() == size_of::<usize>());
    assert!(size_of::<Option<Complete<'static>>>() == size_of::<usize>());
};
