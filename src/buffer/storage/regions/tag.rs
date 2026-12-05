use std::{
    mem::{MaybeUninit, offset_of, take},
    num, ptr, vec,
};

use crate::{
    buffer,
    buffer::{pool::owners, storage, storage::regions},
    mem,
    mem::rc,
};

/// One compact plain backing edge retaining its original root mode.
#[derive(Debug)]
#[repr(transparent)]
pub struct Tag {
    pointer: ptr::NonNull<()>,
}

enum Kind {
    Allocation,
    Vec,
    Pool,
}

impl Tag {
    pub(in crate::buffer) fn allocation(owner: mem::raw::Owner<buffer::raw::Header<()>>) -> Self {
        Self {
            pointer: owner.into_raw().cast(),
        }
    }

    pub(super) fn vec(owner: mem::raw::Owner<Header>) -> Self {
        Self {
            pointer: owner.into_raw().cast().map_addr(|address| address | 0b010),
        }
    }
    pub(in crate::buffer) fn pool<L, M>(owner: owners::Edge<owners::Plain<L>, M>) -> Self
    where
        owners::Plain<L>: buffer::raw::Backing,
    {
        Self {
            pointer: owner.into_raw().cast().map_addr(|address| address | 0b100),
        }
    }

    pub(in crate::buffer) fn bytes(&self) -> usize {
        let pointer = self.untag();
        match self.kind() {
            // SAFETY: each exact tag retains its initialized original backing.
            Kind::Allocation => {
                unsafe { pointer.cast::<crate::buffer::raw::Header<()>>().as_ref() }
                    .capacity()
                    .get() as usize
            }
            Kind::Vec => unsafe { pointer.cast::<Header>().as_ref() }.capacity(),
            Kind::Pool => unsafe { owners::raw::Slot::<owners::Plain>::capacity(pointer.cast()) }
                .get() as usize,
        }
    }

    fn kind(&self) -> Kind {
        if self.pointer.addr().get() & 0b010 != 0 {
            Kind::Vec
        } else if self.pointer.addr().get() & 0b100 != 0 {
            Kind::Pool
        } else {
            Kind::Allocation
        }
    }

    pub(in crate::buffer) fn untag(&self) -> ptr::NonNull<()> {
        // SAFETY: every constructor retains an aligned, non-null backing address.
        self.pointer
            .map_addr(|address| unsafe { num::NonZero::new_unchecked(address.get() & !7) })
    }

    pub(in crate::buffer) fn try_clone(&self) -> Result<Self, rc::Error> {
        // SAFETY: this owner keeps its exact count live during admission.
        unsafe { mem::raw::Edge::try_retain(self) }?;
        Ok(Self {
            pointer: self.pointer,
        })
    }
}

impl Drop for Tag {
    fn drop(&mut self) {
        use mem::raw::{Edge, Target};

        // SAFETY: Drop consumes this exact live backing edge once.
        if unsafe { self.release() } != rc::Release::Last {
            return;
        }
        let pointer = self.untag();
        // SAFETY: Last transfers the exact tagged backing to its finalizer.
        unsafe {
            match self.kind() {
                Kind::Vec => Header::destroy(pointer.cast()),
                Kind::Pool => owners::raw::Slot::<owners::Plain>::destroy(pointer.cast()),
                Kind::Allocation => crate::buffer::raw::Header::<()>::destroy(pointer.cast()),
            }
        }
    }
}

const _: () = {
    assert!(align_of::<crate::buffer::raw::Header<()>>() >= 8);
    assert!(align_of::<regions::Prefix>() >= 8);
    assert!(size_of::<Tag>() == size_of::<usize>());
    assert!(size_of::<Option<Tag>>() == size_of::<usize>());
};

impl buffer::Residency for Option<regions::Tag> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, regions::Tag::bytes)
    }
}

#[repr(C, align(8))]
pub(in crate::buffer) struct Header {
    refs: mem::raw::Count,
    buf: Box<[MaybeUninit<u8>]>,
}

impl Header {
    pub(in crate::buffer) fn try_allocate(
        source: &mut vec::Vec<u8>,
    ) -> Result<storage::Shared<Option<regions::Tag>>, crate::alloc::Exhausted> {
        let slot = crate::alloc::BoxExt::try_new(MaybeUninit::uninit())?;
        let (bytes, len, capacity) = take(source).into_raw_parts();
        let pointer = ptr::NonNull::from(Box::leak(slot).write(Header {
            refs: mem::raw::Count::one(),
            // SAFETY: this control block owns the exact Header layout. The full
            // vector capacity has the same allocation layout as these uninitialized bytes.
            buf: unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(bytes.cast(), capacity)) },
        }));
        // SAFETY: derive coordinates after the Box reaches its final address;
        // the original initialized prefix remains within its complete allocation.
        let extent =
            unsafe { regions::Extent::new(ptr::NonNull::from(&*pointer.as_ref().buf).cast(), len) };
        // SAFETY: the initialized header transfers its initial counted edge.
        let owner = Some(regions::Tag::vec(unsafe {
            mem::raw::Owner::from_raw(pointer)
        }));
        // SAFETY: the vector owner retains this exact initialized extent.
        Ok(unsafe { extent.bind(owner) })
    }

    pub(in crate::buffer) fn capacity(&self) -> usize {
        self.buf.len()
    }
}

// SAFETY: each vector header owns exactly this reference domain.
unsafe impl mem::raw::Edge for Header {
    fn count(&self) -> &mem::raw::Count {
        &self.refs
    }
}

// SAFETY: the count and vector belong to this exact allocated control block.
unsafe impl mem::raw::Target for Header {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: Last transfers the initialized Header and its exact global allocation.
        drop(unsafe { Box::from_raw(pointer.as_ptr()) });
    }
}

const _: () = {
    assert!(size_of::<Header>() == 3 * size_of::<usize>());
    assert!(align_of::<Header>() >= 8);
    assert!(offset_of!(Header, refs) == 0);
};
