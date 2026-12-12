use std::{alloc, marker, mem, num::NonZero, ptr, slice};

pub use bundle::Bundle;
pub use extent::Extent;
pub(in crate::alloc) use kind::Kind;
pub use layout::Layout;
pub use rows::Rows;
pub(in crate::alloc) use sealed::Sealed;
pub use shape::Shape;
pub use uninit::Uninit;

use crate::{
    alloc::{Exhausted, Overflow},
    base::marker::ThreadBound,
};
mod layout;
pub(crate) use layout::Root;

/// Initialization proof for an auxiliary plane reconstructed from its shape.
#[derive(Debug)]
pub struct Initialized;

mod bundle;
mod extent;
mod kind;
mod rows;
mod sealed;
mod shape;
mod uninit;

/// One admitted insertion held by the original vector's exclusive loan.
pub struct Vacant<'a, T>(&'a mut Vec<T>, ThreadBound);

impl<'a, T> Vacant<'a, T> {
    pub(in crate::alloc) fn reserve<const GEOMETRIC: bool>(
        values: &'a mut Vec<T>,
        extra: NonZero<usize>,
    ) -> Result<Self, crate::alloc::Error> {
        Layout::<T>::try_grow::<GEOMETRIC>(values, extra.get())?;
        Ok(Self(values, ThreadBound::NEW))
    }

    pub(in crate::alloc) fn spare(values: &'a mut Vec<T>) -> Option<Self> {
        if values.len() == values.capacity() {
            return None;
        }
        Some(Self(values, ThreadBound::NEW))
    }

    /// Retains one previously admitted insertion.
    /// # Safety
    /// This vector's length is strictly below its capacity.
    pub unsafe fn new(values: &'a mut Vec<T>) -> Self {
        Self(values, ThreadBound::NEW)
    }

    pub fn insert(self, value: T) {
        let Self(values, _bound) = self;
        let len = values.len();
        // SAFETY: admission proved len + 1 fits both usize and this
        // vector's capacity. The retained exclusive loan preserves its
        // allocation and length, including aligned zero-sized storage.
        unsafe {
            values.as_mut_ptr().add(len).write(value);
            values.set_len(len + 1);
        }
    }
}

pub trait VecExt<T> {
    /// Removes one retained resident and returns the tail moved into its place.
    /// # Safety
    /// `index` is below this exclusively borrowed vector's current length.
    unsafe fn swap_remove(&mut self, index: usize) -> (T, Option<&T>);
}

impl<T> VecExt<T> for Vec<T> {
    unsafe fn swap_remove(&mut self, index: usize) -> (T, Option<&T>) {
        let last = self.len() - 1;
        let pointer = self.as_mut_ptr();
        // SAFETY: the retained resident proves nonemptiness; ownership leaves the tail once.
        let value = unsafe { pointer.add(last).read() };
        unsafe { self.set_len(last) };
        if index == last {
            return (value, None);
        }
        // SAFETY: the distinct admitted index remains initialized in the shortened vector.
        let slot = unsafe { &mut *pointer.add(index) };
        (mem::replace(slot, value), Some(slot))
    }
}

/// Proof that an extent describes a zero-length allocation.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Empty<E: Extent>(E);

impl<E: Extent> Empty<E> {
    /// # Safety
    /// `extent` must report zero through its `Extent` implementation.
    pub const unsafe fn assume(extent: E) -> Self {
        Self(extent)
    }

    pub(in crate::alloc) const fn into_inner(self) -> E {
        self.0
    }
}

/// Exact stored extent and its canonical zero-based index domain.
///
/// # Safety
/// Copies retain immutable `len`; `Index` represents every position below `len`.
pub unsafe trait TailExtent: Extent {
    #[doc(hidden)]
    type Index: TailIndex;
}

// SAFETY: `0..self` yields exactly `self` ordered indices.
unsafe impl TailExtent for usize {
    type Index = usize;
}

// SAFETY: the nonzero count is retained; the range yields every u32 index once.
unsafe impl TailExtent for NonZero<u32> {
    type Index = u32;
}

// SAFETY: the retained count yields every u16 index once in order.
unsafe impl TailExtent for NonZero<u16> {
    type Index = u16;
}

/// An immutable zero-based storage offset.
pub trait TailIndex: Copy + Sealed {
    #[doc(hidden)]
    fn get(self) -> usize;
}

impl TailIndex for usize {
    fn get(self) -> usize {
        self
    }
}

impl TailIndex for u16 {
    fn get(self) -> usize {
        usize::from(self)
    }
}

impl TailIndex for u32 {
    fn get(self) -> usize {
        const { assert!(usize::BITS >= u32::BITS) };
        self as usize
    }
}

#[repr(C)]
pub struct Tail<S, T> {
    prior: S,
    offset: usize,
    value: marker::PhantomData<fn() -> T>,
}

pub trait Recipe: Sized {
    type Fields;

    fn try_build(self) -> Result<Bundle<Self::Fields>, Overflow>;

    /// # Safety
    /// A nominal proof must establish that this exact field sequence fits.
    unsafe fn build(self) -> Bundle<Self::Fields>;

    fn tail<T>(self, len: usize) -> impl Recipe<Fields = Tail<Self::Fields, T>> {
        layout::Tail {
            prior: self,
            len,
            value: marker::PhantomData,
        }
    }
}

/// Global allocation operations for one exact standard layout.
pub trait LayoutExt: Sized {
    /// Allocates uninitialized storage, or an aligned dangling pointer for an empty layout.
    /// The pointer's type does not establish initialization, size, or alignment for `T`.
    fn try_allocate<T>(self) -> Result<ptr::NonNull<T>, Exhausted>;

    /// # Safety
    /// `pointer` transfers a live allocation made with this exact layout.
    /// All contained values and borrows must have ended. Empty layouts need no allocation.
    unsafe fn deallocate<T>(self, pointer: ptr::NonNull<T>);
}

impl LayoutExt for alloc::Layout {
    fn try_allocate<T>(self) -> Result<ptr::NonNull<T>, Exhausted> {
        if self.size() == 0 {
            return Ok(self.dangling_ptr().cast());
        }
        // SAFETY: the layout is valid and its zero-sized case returned above.
        unsafe { try_new(self, false) }
    }

    unsafe fn deallocate<T>(self, pointer: ptr::NonNull<T>) {
        if self.size() != 0 {
            // SAFETY: the caller retains the allocation and this layout is nonzero.
            unsafe { dealloc(self, pointer) };
        }
    }
}

/// # Safety
/// This validated layout has nonzero size; zeroed selects initialization only.
pub(crate) unsafe fn try_new<T>(
    layout: alloc::Layout,
    zeroed: bool,
) -> Result<ptr::NonNull<T>, Exhausted> {
    // SAFETY: the caller proves this exact validated layout is nonzero.
    let pointer = unsafe {
        if zeroed {
            alloc::alloc_zeroed(layout)
        } else {
            alloc::alloc(layout)
        }
    };
    ptr::NonNull::new(pointer.cast()).ok_or(Exhausted)
}

/// # Safety
/// `pointer` identifies a live allocation made with this exact nonzero layout.
pub(crate) unsafe fn dealloc<T>(layout: alloc::Layout, pointer: ptr::NonNull<T>) {
    // SAFETY: the caller transfers the original nonzero pointer-layout pair.
    unsafe { alloc::dealloc(pointer.cast().as_ptr(), layout) };
}

/// # Safety
/// `pointer` identifies a live nonzero allocation made with `layout`;
/// `target` is nonzero and has the same alignment.
pub(crate) unsafe fn resize(
    layout: alloc::Layout,
    pointer: ptr::NonNull<u8>,
    target: alloc::Layout,
) -> Result<ptr::NonNull<u8>, Exhausted> {
    // SAFETY: the caller retains the exact allocation and proves a nonzero
    // target with unchanged alignment. Failure leaves the old allocation live.
    let pointer = unsafe { alloc::realloc(pointer.as_ptr(), layout, target.size()) };
    ptr::NonNull::new(pointer).ok_or(Exhausted)
}

pub struct Fields<'a, S> {
    fields: &'a S,
    pointer: ptr::NonNull<u8>,
}

impl<T> Fields<'_, Layout<T>> {
    pub const fn root(self) -> ptr::NonNull<T> {
        self.pointer.cast()
    }
}

impl<'a, S, T> Fields<'a, Tail<S, T>> {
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

pub struct Lot<E: Shape> {
    memory: ptr::NonNull<u8>,
    extent: E,
}

impl<E: Shape> Lot<E> {
    fn try_new(extent: E) -> Result<Self, Exhausted> {
        Ok(Self {
            memory: LayoutExt::try_allocate(extent.layout())?,
            extent,
        })
    }

    fn plane<K: Kind>(&self) -> ptr::NonNull<[K::Item<E>]> {
        let (offset, count) = K::span(&self.extent);
        let start = unsafe { self.memory.add(offset) };
        ptr::NonNull::slice_from_raw_parts(start.cast(), count)
    }

    fn block<S, X, R>(self, tail: ptr::NonNull<E::Tail>, state: S, extra: X) -> Block<E, S, X, R> {
        Block {
            root: self.memory.cast(),
            tail,
            extent: self.extent,
            state,
            extra,
        }
    }
}

pub trait Done<E: Shape> {
    fn release(lot: &Lot<E>);
}

impl<E: Shape> Done<E> for () {
    fn release(lot: &Lot<E>) {
        unsafe { LayoutExt::deallocate(lot.extent.layout(), lot.memory) };
    }
}

impl<E: Shape, D: Done<E>, K: Kind> Done<E> for (D, K) {
    fn release(lot: &Lot<E>) {
        unsafe { ptr::drop_in_place(lot.plane::<K>().as_ptr()) };
        D::release(lot);
    }
}

/// One allocation retaining its plane initialization states and compact extent.
#[derive(Debug)]
#[repr(C)]
pub struct Block<E: Shape, S, X = (), R = mem::MaybeUninit<<E as Shape>::Root>> {
    root: ptr::NonNull<R>,
    tail: ptr::NonNull<E::Tail>,
    extent: E,
    pub state: S,
    extra: X,
}

impl<E: Shape<Last = ()>, S> Block<E, S, Initialized, E::Root> {
    pub fn values(&self) -> &[E::Extra] {
        // SAFETY: Shape retains this initialized plane's complete allocation offset.
        let extra = unsafe { self.as_ptr().byte_add(self.extent.extra()).cast() };
        // SAFETY: the initialized plane has the exact root length and owner borrow.
        unsafe { slice::from_raw_parts(extra, self.extent.len()) }
    }
}

impl<E: Shape, S, X, R> Drop for Block<E, S, X, R> {
    fn drop(&mut self) {
        // SAFETY: this owner drops its complete initialized root plane before
        // releasing the exact allocation retained by its immutable Shape.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                self.root.as_ptr(),
                self.extent.len(),
            ));
            LayoutExt::deallocate(self.extent.layout(), self.root);
        }
    }
}

impl<E: Shape, S, X, R> Block<E, S, X, R> {
    /// The root allocation pointer without borrowing its elements.
    pub(crate) const fn as_ptr(&self) -> *mut R {
        self.root.as_ptr()
    }

    pub const fn extent(&self) -> &E {
        &self.extent
    }

    pub fn tail(&self) -> &[E::Tail] {
        // SAFETY: every constructor initializes exactly `tail_len` Tail values
        // at the aligned disjoint offset retained by this Shape, and the shared
        // borrow keeps the owning allocation live.
        unsafe { slice::from_raw_parts(self.tail.as_ptr(), self.extent.tail_len()) }
    }

    /// Exclusively borrows the inline state and both disjoint initialized planes.
    pub fn parts_mut(&mut self) -> (&mut S, &mut [R], &mut [E::Tail]) {
        // SAFETY: construction retains initialized R and Tail planes in Shape's
        // disjoint allocation, separate from the exclusively borrowed inline state.
        unsafe {
            (
                &mut self.state,
                slice::from_raw_parts_mut(self.root.as_ptr(), self.extent.len()),
                slice::from_raw_parts_mut(self.tail.as_ptr(), self.extent.tail_len()),
            )
        }
    }
}

impl<E: Shape, S, X, R> AsRef<[R]> for Block<E, S, X, R> {
    fn as_ref(&self) -> &[R] {
        // SAFETY: construction initializes exactly `len` R values at `root` in
        // the Shape's first aligned, disjoint plane, and the shared borrow keeps
        // them initialized for its whole duration.
        unsafe { slice::from_raw_parts(self.root.as_ptr(), self.extent.len()) }
    }
}

impl<E: Shape, S, X, R> AsMut<[R]> for Block<E, S, X, R> {
    fn as_mut(&mut self) -> &mut [R] {
        // SAFETY: the exclusive borrow covers the initialized root plane.
        unsafe { slice::from_raw_parts_mut(self.root.as_ptr(), self.extent.len()) }
    }
}

impl<E: Shape, S> Block<E, S, ptr::NonNull<E::Extra>, mem::MaybeUninit<E::Root>> {
    pub fn values(&self) -> &[E::Extra] {
        // SAFETY: the `Uninit::finish` contract retains this initialized
        // `len`-element Extra plane at its admitted address; the borrow
        // keeps the plane and owner live.
        unsafe { slice::from_raw_parts(self.extra.as_ptr(), self.extent.len()) }
    }

    pub fn values_mut(&mut self) -> &mut [E::Extra] {
        // SAFETY: the `NonNull<E::Extra>` state proves the same initialized
        // `len`-element plane as `values`; the exclusive borrow additionally
        // excludes every other access to it.
        unsafe { slice::from_raw_parts_mut(self.extra.as_ptr(), self.extent.len()) }
    }
}

type Parts<E, S> = Block<
    E,
    S,
    (
        ptr::NonNull<<E as Shape>::Extra>,
        ptr::NonNull<<E as Shape>::Last>,
    ),
>;

impl<E: Rows, S> Parts<E, S> {
    pub fn extra(&self) -> (&[E::Extra], &[E::Last]) {
        // SAFETY: the `(NonNull<E::Extra>, NonNull<E::Last>)` state is produced
        // only by `finish`, which initialized both equal-length auxiliary
        // planes through Rows at these disjoint Shape offsets; the shared borrow
        // keeps the owning allocation and both planes live.
        unsafe {
            (
                slice::from_raw_parts(self.extra.0.as_ptr(), self.extent.len()),
                slice::from_raw_parts(self.extra.1.as_ptr(), self.extent.len()),
            )
        }
    }

    pub fn extra_mut(&mut self) -> (&mut [E::Extra], &mut [E::Last]) {
        // SAFETY: Shape proves both initialized auxiliary planes are disjoint
        // and each has exactly len entries in this exclusive allocation borrow.
        unsafe {
            (
                slice::from_raw_parts_mut(self.extra.0.as_ptr(), self.extent.len()),
                slice::from_raw_parts_mut(self.extra.1.as_ptr(), self.extent.len()),
            )
        }
    }
}
