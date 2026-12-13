use std::{alloc, marker, mem, num::NonZero, ptr};

use crate::{alloc::Overflow, base::num};

mod block;
mod bundle;
mod extent;
mod layout;
mod rows;
mod shape;
mod uninit;
mod vacant;

pub use block::Block;
use block::{Done, Kind, Lot};
pub use bundle::Bundle;
pub(crate) use extent::Empty;
pub use extent::Extent;
pub use layout::Layout;
pub use rows::Rows;
pub use shape::Shape;
pub use uninit::Uninit;
pub use vacant::Vacant;

type Pair<E> = (
    ptr::NonNull<<E as Shape>::Extra>,
    ptr::NonNull<<E as Shape>::Last>,
);
type Parts<E, S> = Block<E, S, Pair<E>>;
type Marker<T> = marker::PhantomData<fn() -> T>;

/// Initialization proof for an auxiliary plane reconstructed from its shape.
#[derive(Debug)]
pub struct Initialized;

pub trait VecExt<T> {
    /// Removes one retained resident and returns the tail moved into its place.
    /// # Safety
    /// `index` is below this exclusively borrowed vector's current length.
    unsafe fn swap_remove(&mut self, index: usize) -> (T, Option<&T>);
}

/// Exact stored extent and its canonical zero-based index domain.
///
/// # Safety
/// Copies retain immutable `len`; `Index` represents every position below `len`.
pub unsafe trait TailExtent: Extent {
    #[doc(hidden)]
    type Index: num::raw::Width;
}

#[repr(C)]
pub struct Tail<S, T> {
    prior: S,
    offset: usize,
    value: Marker<T>,
}

#[repr(C)]
pub struct Columns<R, T, X, L, C, N = ()> {
    roots: C,
    tails: N,
    types: Marker<(R, T, X, L)>,
}

impl<R, T, X, L, C: Extent> Columns<R, T, X, L, C> {
    pub fn try_new(count: C) -> Result<Self, Overflow> {
        if count.len() > Self::EXTRA_MAX {
            return Err(Overflow);
        }
        Ok(Self {
            roots: count,
            tails: (),
            types: marker::PhantomData,
        })
    }
}

// SAFETY: EXTRA_MAX admits the complete aligned layout at the retained immutable count.
unsafe impl<R, T, X, L, C: Extent> Shape for Columns<R, T, X, L, C> {
    type Root = R;
    type Tail = T;
    type Extra = X;
    type Last = L;

    fn len(&self) -> usize {
        self.roots.len()
    }
}

// SAFETY: the unit tail count selects the common length for every plane.
unsafe impl<R, T, X, L, C: Extent> Rows for Columns<R, T, X, L, C> {}

impl<R, T, X> Columns<R, T, X, (), u32, u32> {
    pub fn try_split(roots: u32, tails: u32) -> Result<Self, Overflow> {
        Bundle::try_layout::<Self>(roots as usize, tails as usize)?;
        Ok(Self {
            roots,
            tails,
            types: marker::PhantomData,
        })
    }
}

unsafe impl<R, T, X> Shape for Columns<R, T, X, (), u32, u32> {
    type Root = R;
    type Tail = T;
    type Extra = X;
    type Last = ();

    fn len(&self) -> usize {
        self.roots as usize
    }

    fn tail_len(&self) -> usize {
        self.tails as usize
    }
}

impl<R, T> Columns<R, T, (), (), NonZero<u32>, u32> {
    pub const fn pair(roots: NonZero<u32>, tails: u32) -> Self {
        const {
            assert!(usize::BITS >= 64);
            assert!(Bundle::try_layout::<Self>(u32::MAX as usize, u32::MAX as usize).is_ok());
        }
        Self {
            roots,
            tails,
            types: marker::PhantomData,
        }
    }
}

// SAFETY: pair admits the maximum of both independent counts. The unit planes occupy no bytes.
unsafe impl<R, T> Shape for Columns<R, T, (), (), NonZero<u32>, u32> {
    type Root = R;
    type Tail = T;
    type Extra = ();
    type Last = ();

    fn len(&self) -> usize {
        self.roots.get() as usize
    }

    fn tail_len(&self) -> usize {
        self.tails as usize
    }

    fn layout(&self) -> alloc::Layout {
        let align = NonZero::<usize>::MIN.saturating_add(mem::align_of::<R>() - 1);
        // SAFETY: offset aligns T, and the admitted padded maximum bounds this unpadded end.
        unsafe { Layout::<T>::at(self.offset(), self.tail_len(), align) }
    }
}

pub trait Recipe: Sized {
    type Fields;

    fn try_build(self) -> Result<Bundle<Self::Fields>, Overflow>;

    /// # Safety
    /// A nominal proof must establish that this exact field sequence fits.
    unsafe fn build(self) -> Bundle<Self::Fields>;

    fn tail<T>(self, len: usize) -> impl Recipe<Fields = Tail<Self::Fields, T>> {
        bundle::Tail {
            prior: self,
            len,
            value: marker::PhantomData,
        }
    }
}
