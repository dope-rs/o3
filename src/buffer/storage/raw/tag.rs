use std::{
    mem::{MaybeUninit, offset_of, take},
    num, ptr, vec,
};

use crate::{
    buffer,
    buffer::{pool::owners, storage},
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
            Kind::Vec => unsafe { pointer.cast::<Header>().as_ref() }.buf.len(),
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
    assert!(align_of::<storage::raw::Prefix>() >= 8);
    assert!(size_of::<Tag>() == size_of::<usize>());
    assert!(size_of::<Option<Tag>>() == size_of::<usize>());
};

impl buffer::Residency for Option<Tag> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, Tag::bytes)
    }
}

#[repr(C, align(8))]
struct Header {
    refs: mem::raw::Count,
    buf: Box<[MaybeUninit<u8>]>,
}

impl Tag {
    pub(in crate::buffer) fn try_vec<V: Default + Into<vec::Vec<u8>>>(
        source: &mut V,
    ) -> Result<storage::Shared, crate::alloc::Exhausted> {
        let slot = crate::alloc::BoxExt::try_new(MaybeUninit::uninit())?;
        let (bytes, len, capacity) = take(source).into().into_raw_parts();
        let header = Box::leak(slot).write(Header {
            refs: mem::raw::Count::one(),
            // SAFETY: the vector transfers the complete allocation, including its spare capacity.
            buf: unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(bytes.cast(), capacity)) },
        });
        // SAFETY: the final backing retains the original initialized prefix unchanged.
        let extent =
            unsafe { storage::raw::Extent::new(ptr::NonNull::from(&*header.buf).cast(), len) };
        let pointer = ptr::NonNull::from(header)
            .cast()
            .map_addr(|address| address | 0b010);
        // SAFETY: this new vector edge owns the header and its initialized prefix.
        Ok(unsafe { extent.bind(Some(Self { pointer })) })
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

// SAFETY: each plain backing stores its exact Count at offset zero.
unsafe impl mem::raw::Edge for Tag {
    fn count(&self) -> &mem::raw::Count {
        // SAFETY: the source edge keeps its initialized first field live.
        unsafe { self.untag().cast().as_ref() }
    }
}

// SAFETY: the concrete edge retains its original allocation, ownership, and lifetime.
unsafe impl buffer::raw::Retain for Tag {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        self.try_clone()
    }
}
