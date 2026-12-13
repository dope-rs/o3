use std::{
    alloc::Layout,
    mem::{MaybeUninit, size_of_val},
};

use crate::alloc::{self, Blank, Error, Exhausted, array};

#[derive(Clone, Copy, Debug)]
pub struct Global;

impl Global {
    fn single<T>(self) -> Result<Box<MaybeUninit<T>>, Exhausted> {
        let data = alloc::raw::Layout::try_allocate(Layout::new::<T>())?;
        // SAFETY: the allocation has T's exact layout, including an aligned dangling pointer for a ZST.
        Ok(unsafe { Box::from_raw(data.as_ptr()) })
    }

    /// Fallible allocation for one boxed value.
    pub fn try_box<T>(self, value: T) -> Result<Box<T>, Exhausted> {
        Ok(Box::write(self.single()?, value))
    }

    pub fn try_fixed<T, const N: usize>(self) -> Result<Box<[MaybeUninit<T>; N]>, Exhausted> {
        let data = self.single::<[MaybeUninit<T>; N]>()?;
        // SAFETY: every element of this fixed array may remain uninitialized.
        Ok(unsafe { data.assume_init() })
    }

    pub fn try_filled<T: Copy, const N: usize>(self, value: T) -> Result<Box<[T; N]>, Exhausted> {
        let mut data = self.try_fixed::<T, N>()?;
        data.fill(MaybeUninit::new(value));
        // SAFETY: all N elements are initialized in the allocation with the same layout as [T; N].
        Ok(unsafe { Box::from_raw(Box::into_raw(data).cast::<[T; N]>()) })
    }

    pub fn try_uninit<T>(self, len: usize) -> Result<Box<[MaybeUninit<T>]>, Error> {
        array::raw::Block::try_new(len, ()).map(array::raw::Block::into_boxed)
    }

    pub fn try_copy<T: Copy>(self, source: &[T]) -> Result<Box<[T]>, Exhausted> {
        let mut block = array::Plan::from_slice(source).try_allocate(())?;
        if size_of_val(source) != 0 {
            block.write_copy_of_slice(source);
        }
        // SAFETY: the slice's plan supplied the exact extent and the copy initialized it in full.
        Ok(unsafe { block.assume_init() }.into_boxed())
    }

    /// Fallible ownership of an already validated UTF-8 string.
    pub fn try_string(self, source: &str) -> Result<String, Exhausted> {
        let bytes = self.try_copy(source.as_bytes())?.into_vec();
        // SAFETY: the complete allocation is an exact copy of this valid UTF-8 string.
        Ok(unsafe { String::from_utf8_unchecked(bytes) })
    }

    pub fn try_lower_u8(self, source: &[u8]) -> Result<Vec<u8>, Exhausted> {
        let mut block = array::Plan::from_slice(source).try_allocate(())?;
        for (slot, byte) in block.iter_mut().zip(source) {
            slot.write(byte.to_ascii_lowercase());
        }
        Ok(unsafe { block.assume_init() }.into_vec())
    }

    pub fn try_lower(self, source: &str) -> Result<String, Exhausted> {
        let bytes = self.try_lower_u8(source.as_bytes())?;
        Ok(unsafe { String::from_utf8_unchecked(bytes) })
    }

    pub fn try_repeat<T: Copy>(self, len: usize, value: T) -> Result<Box<[T]>, Error> {
        Ok(array::raw::Block::try_new(len, ())?
            .repeat(value)
            .into_boxed())
    }

    pub fn try_default<T: Default>(self, len: usize) -> Result<Box<[T]>, Error> {
        Ok(array::raw::Block::try_new(len, ())?.defaults().into_boxed())
    }

    pub fn try_blank<T: Blank>(self, len: usize) -> Result<Box<[T]>, Error> {
        let block = array::raw::Block::try_new(len, ())?;
        Ok(array::raw::Fill::new(block).blank().into_boxed())
    }

    pub fn try_vec<T>(self, capacity: usize) -> Result<Vec<T>, Error> {
        Ok(array::Plan::try_new(capacity)?.try_vec()?)
    }

    pub fn try_grow<T>(self, values: &mut Vec<T>, extra: usize) -> Result<(), Error> {
        alloc::raw::Layout::<T>::try_grow::<false>(values, extra)
    }

    pub fn try_reserve<T>(self, values: &mut Vec<T>, extra: usize) -> Result<(), Error> {
        alloc::raw::Layout::<T>::try_grow::<true>(values, extra)
    }
}

const _: () = assert!(size_of::<Global>() == 0);
