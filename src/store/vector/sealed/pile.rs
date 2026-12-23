use crate::{
    proof::{range, width},
    store::{layout, zero},
};
use std::{alloc, marker, ptr};

type Count<T> = range::Fitted<usize, range::Reach<T>>;

pub struct Pile<T>(marker::PhantomData<T>);

impl<T> Pile<T> {
    const fn cells(count: Count<T>) -> alloc::Layout {
        // SAFETY: a `Reach` of cells is at most as many as one block of memory may hold
        unsafe {
            alloc::Layout::from_size_align_unchecked(count.get() * size_of::<T>(), align_of::<T>())
        }
    }

    fn block<const ZERO: bool>(spec: alloc::Layout) -> Result<ptr::NonNull<T>, layout::Starved> {
        use std::alloc::{Allocator as _, Global};
        let made = if ZERO {
            Global.allocate_zeroed(spec)
        } else {
            Global.allocate(spec)
        };
        match made {
            Ok(block) => Ok(block.cast()),
            Err(_refused) => Err(layout::Starved(spec)),
        }
    }

    pub fn reserve<W: width::Bitwidth, C: range::Clause>(
        capacity: range::Fitted<W, C>,
    ) -> Result<Vec<T>, layout::Starved> {
        let count = capacity.fit();
        let base = Self::block::<false>(Self::cells(count))?;
        // SAFETY: a block of its own with the layout of these cells, none of them is filled
        Ok(unsafe { Vec::from_parts(base, 0, count.get()) })
    }

    pub fn paired(source: &[T]) -> Result<Vec<T>, layout::Starved> {
        Self::reserve(range::Reach::items(source))
    }
}

impl<T: zero::Zeroed> Pile<T> {
    pub(crate) fn zeroed() -> Result<Box<T>, layout::Starved> {
        let place = Self::block::<true>(alloc::Layout::new::<T>())?;
        // SAFETY: a block of its own with the layout of `T`, zero is a value of it
        Ok(unsafe { Box::from_non_null(place) })
    }
}

impl<T: Copy> Pile<T> {
    pub fn copy(source: &[T]) -> Result<Vec<T>, layout::Starved> {
        let mut items = Self::paired(source)?;
        items.extend_from_slice(source);
        Ok(items)
    }
}

impl Pile<u8> {
    pub fn string<W: width::Bitwidth, C: range::Clause>(
        capacity: range::Fitted<W, C>,
    ) -> Result<String, layout::Starved> {
        let bytes = Self::reserve(capacity)?;
        // SAFETY: a vector without bytes is text
        Ok(unsafe { String::from_utf8_unchecked(bytes) })
    }

    pub fn text(source: &str) -> Result<String, layout::Starved> {
        let mut text = Self::string(range::Reach::bytes(source.as_bytes()))?;
        text.push_str(source);
        Ok(text)
    }
}
