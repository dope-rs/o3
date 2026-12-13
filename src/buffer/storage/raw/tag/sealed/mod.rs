use std::{
    marker::PhantomData,
    mem::{MaybeUninit, offset_of, take},
    num, ptr, vec,
};

use crate::{
    buffer::{self, pool::owners, storage},
    mem::{self, rc},
};

mod init;
pub(in crate::buffer) use init::{Complete, Init};

const RESIDENT: usize = 1;
const VECTOR: usize = 2;
const POOL: usize = 4;

#[derive(Debug)]
#[repr(transparent)]
struct Root<P: buffer::raw::Policy, const FULL: bool> {
    pointer: ptr::NonNull<()>,
    ownership: PhantomData<Init<P>>,
}

impl<P: buffer::raw::Policy, const FULL: bool> Root<P, FULL> {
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
            .map_addr(|address| unsafe { num::NonZero::new_unchecked(address.get() & !mask) })
    }

    fn try_clone(&self) -> Result<Self, rc::Error> {
        // SAFETY: this owner keeps its exact count live during admission.
        unsafe { mem::raw::Edge::try_retain(self) }?;
        Ok(Self { ..*self })
    }
}

unsafe impl<P: buffer::raw::Policy, const FULL: bool> mem::raw::Edge for Root<P, FULL> {
    fn count(&self) -> &mem::raw::Count {
        // SAFETY: the source edge keeps its initialized first field live.
        unsafe { self.untag().cast().as_ref() }
    }
}

impl<P: buffer::raw::Policy, const FULL: bool> Drop for Root<P, FULL> {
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
                Header::destroy(pointer.cast());
            } else if !FULL && self.is_tagged(POOL) {
                owners::raw::Slot::<owners::Plain>::destroy(pointer.cast());
            } else {
                buffer::raw::Header::<()>::destroy(pointer.cast());
            }
        }
    }
}

/// One compact plain backing edge retaining its original root mode.
#[derive(Debug)]
#[repr(transparent)]
pub struct Tag(Root<(), false>);

#[repr(C, align(8))]
struct Header {
    refs: mem::raw::Count,
    buf: Box<[MaybeUninit<u8>]>,
}

impl Header {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: Last transfers the initialized header and its exact global allocation.
        drop(unsafe { Box::from_raw(pointer.as_ptr()) });
    }
}

impl Tag {
    pub(in crate::buffer) fn allocation(owner: mem::raw::Owner<buffer::raw::Header<()>>) -> Self {
        Self(unsafe { Root::new(owner.into_raw(), 0) })
    }

    pub(in crate::buffer) fn pool<L, M>(owner: owners::Edge<owners::Plain<L>, M>) -> Self
    where
        owners::Plain<L>: buffer::raw::Backing,
    {
        Self(unsafe { Root::new(owner.into_raw(), POOL) })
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
            Ok(extent.bind(Some(Self(Root::new(ptr::NonNull::from(header), VECTOR)))))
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

    pub(in crate::buffer) fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}

impl buffer::Residency for Option<Tag> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, Tag::bytes)
    }
}

// SAFETY: each plain backing stores its exact Count at offset zero.
unsafe impl mem::raw::Edge for Tag {
    fn count(&self) -> &mem::raw::Count {
        self.0.count()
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
};
