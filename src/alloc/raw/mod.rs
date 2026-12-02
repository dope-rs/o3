use std::{alloc, marker, mem, num::NonZero, ptr, slice};

pub use extent::Extent;
pub use layout::Layout;
pub use rows::Rows;
pub use shape::Shape;

use crate::{
    alloc::{Exhausted, Overflow},
    base::marker::ThreadBound,
};
mod layout;
pub(crate) use layout::Root;
pub use resident::Resident;

/// Initialization proof for an auxiliary plane reconstructed from its shape.
#[derive(Debug)]
pub struct Initialized;

mod extent;
mod resident;
mod rows;
mod shape;

/// One admitted insertion held by the original vector's exclusive loan.
pub struct Vacant<'a, T>(&'a mut Vec<T>, ThreadBound);

impl<'a, T> Vacant<'a, T> {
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
/// Copies retain immutable `len`; `indices` yields `0..len` exactly once in order.
pub unsafe trait TailExtent: Extent {
    #[doc(hidden)]
    type Index: TailIndex;

    #[doc(hidden)]
    fn indices(self) -> impl Iterator<Item = Self::Index>;
}

// SAFETY: `0..self` yields exactly `self` ordered indices.
unsafe impl TailExtent for usize {
    type Index = usize;

    fn indices(self) -> impl Iterator<Item = Self::Index> {
        0..self
    }
}

// SAFETY: the nonzero count is retained; the range yields every u32 index once.
unsafe impl TailExtent for NonZero<u32> {
    type Index = u32;

    fn indices(self) -> impl Iterator<Item = Self::Index> {
        0..self.get()
    }
}

// SAFETY: the retained count yields every u16 index once in order.
unsafe impl TailExtent for NonZero<u16> {
    type Index = u16;

    fn indices(self) -> impl Iterator<Item = Self::Index> {
        0..self.get()
    }
}

/// An immutable zero-based storage offset.
///
/// # Safety
/// Every copy must retain the same exact offset without truncation.
pub unsafe trait TailIndex: Copy {
    #[doc(hidden)]
    fn get(self) -> usize;
}

unsafe impl TailIndex for usize {
    fn get(self) -> usize {
        self
    }
}

unsafe impl TailIndex for u16 {
    fn get(self) -> usize {
        usize::from(self)
    }
}

unsafe impl TailIndex for u32 {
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

pub(in crate::alloc) fn init<T>(
    entries: &mut [mem::MaybeUninit<T>],
    mut make: impl FnMut(usize) -> T,
) {
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.write(make(index));
    }
}

/// Writes paired rows in order; the caller retains each plane's complete
/// extent and initialization proof, including an uninitialized first plane.
pub(in crate::alloc) fn pair<T, U>(
    entries: &mut [mem::MaybeUninit<T>],
    other: &mut [mem::MaybeUninit<U>],
    make: impl Fn(usize) -> (mem::MaybeUninit<T>, U),
) {
    for (index, (first, second)) in entries.iter_mut().zip(other).enumerate() {
        let (left, right) = make(index);
        *first = left;
        second.write(right);
    }
}

#[repr(C)]
pub struct Bundle<S> {
    layout: alloc::Layout,
    fields: S,
}

impl Bundle<()> {
    /// Checks the complete field sequence declared by a Shape without creating
    /// an instance that would already claim its allocation is representable.
    pub const fn try_layout<S: Shape + ?Sized>(
        len: usize,
        tail_len: usize,
    ) -> Result<alloc::Layout, Overflow> {
        let layout = match Layout::<S::Root>::try_layout(len) {
            Ok(layout) => layout,
            Err(error) => return Err(error),
        };
        let layout = match Layout::<S::Tail>::try_extend(layout, tail_len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        let layout = match Layout::<S::Extra>::try_extend(layout, len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        let layout = match Layout::<S::Last>::try_extend(layout, len) {
            Ok((layout, _)) => layout,
            Err(error) => return Err(error),
        };
        Ok(layout.pad_to_align())
    }

    pub(crate) fn try_root<T>(len: usize) -> Result<Bundle<Layout<T>>, Overflow> {
        Ok(Bundle {
            layout: Layout::<T>::try_layout(len)?,
            fields: Layout(marker::PhantomData),
        })
    }

    /// # Safety
    /// The caller carries a nominal proof that this exact array layout fits.
    pub(crate) const unsafe fn root<T>(len: usize) -> Bundle<Layout<T>> {
        Bundle {
            layout: unsafe { Layout::<T>::layout(len) },
            fields: Layout(marker::PhantomData),
        }
    }
}

impl<S> Bundle<S> {
    pub(crate) const fn layout(&self) -> alloc::Layout {
        self.layout.pad_to_align()
    }

    /// Allocates these exact fields and retains their layout for raw projection.
    pub fn try_allocate(&self) -> Result<Fields<'_, S>, Exhausted> {
        Ok(Fields {
            fields: &self.fields,
            pointer: LayoutExt::try_allocate(self.layout())?,
        })
    }

    /// # Safety
    /// `pointer` identifies a live allocation made with this exact bundle.
    /// No owner or field projection may access the allocation after this call.
    pub unsafe fn deallocate(&self, pointer: ptr::NonNull<u8>) {
        unsafe { LayoutExt::deallocate(self.layout(), pointer) }
    }
}

impl<S> Bundle<S> {
    pub fn try_tail<T>(self, len: usize) -> Result<Bundle<Tail<S, T>>, Overflow> {
        let (layout, offset) = Layout::<T>::try_extend(self.layout, len)?;
        Ok(Bundle {
            layout,
            fields: Tail {
                prior: self.fields,
                offset,
                value: marker::PhantomData,
            },
        })
    }

    /// # Safety
    /// The caller carries a nominal proof that this exact extension fits.
    pub unsafe fn tail<T>(self, len: usize) -> Bundle<Tail<S, T>> {
        // SAFETY: the nominal proof covers this exact array extension.
        let (layout, offset) = unsafe { Layout::<T>::extend(self.layout, len) };
        Bundle {
            layout,
            fields: Tail {
                prior: self.fields,
                offset,
                value: marker::PhantomData,
            },
        }
    }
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

/// An unpublished allocation whose planes can only be borrowed uninitialized.
pub struct Uninit<E: Shape> {
    memory: ptr::NonNull<u8>,
    extent: E,
}

impl<E: Shape> Uninit<E> {
    pub fn try_new(extent: E) -> Result<Self, Exhausted> {
        let plan = extent.layout();
        Ok(Self {
            memory: LayoutExt::try_allocate(plan)?,
            extent,
        })
    }

    pub fn planes_mut(&mut self) -> Arrays<'_, E::Root, E::Tail, E::Extra, E::Last> {
        let len = self.extent.len();
        // SAFETY: Shape binds all four aligned, disjoint planes to this exact
        // unpublished allocation; the exclusive owner borrow covers them all.
        unsafe {
            (
                slice::from_raw_parts_mut(self.memory.cast().as_ptr(), len),
                slice::from_raw_parts_mut(
                    self.memory.add(self.extent.offset()).cast().as_ptr(),
                    self.extent.tail_len(),
                ),
                slice::from_raw_parts_mut(
                    self.memory.add(self.extent.extra()).cast().as_ptr(),
                    len,
                ),
                slice::from_raw_parts_mut(self.memory.add(self.extent.last()).cast().as_ptr(), len),
            )
        }
    }

    /// # Safety
    /// Root has R's exact layout and initialization, Tail is initialized, and
    /// extra retains the auxiliary planes' locations and initialization states.
    pub unsafe fn finish<S, X, R>(self, state: S, extra: X) -> Block<E, S, X, R> {
        // SAFETY: the retained Shape proves the exact tail offset.
        let tail = unsafe { self.memory.add(self.extent.offset()) }.cast();
        Block {
            root: self.memory.cast(),
            tail,
            extent: self.extent,
            state,
            extra,
        }
    }
}

type Arrays<'a, A, B, C, D> = (
    &'a mut [mem::MaybeUninit<A>],
    &'a mut [mem::MaybeUninit<B>],
    &'a mut [mem::MaybeUninit<C>],
    &'a mut [mem::MaybeUninit<D>],
);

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

impl<E: Rows> Uninit<E> {
    pub(crate) fn try_fill<S>(
        extent: E,
        state: S,
        init: impl Fn(usize) -> (mem::MaybeUninit<E::Root>, E::Tail),
    ) -> Result<Block<E, S>, Exhausted> {
        const { assert!(!mem::needs_drop::<E::Tail>()) };
        let mut memory = Uninit::try_new(extent)?;
        let (roots, tails, _, _) = memory.planes_mut();
        pair(roots, tails, init);
        // SAFETY: Rows gives equal lengths; the loop wrote every tail entry.
        Ok(unsafe { memory.finish(state, ()) })
    }
}

impl<E: Shape> Uninit<E> {
    pub fn try_from_fn<S>(
        extent: E,
        state: S,
        root: impl Fn(usize) -> E::Root,
        tail: impl Fn(usize) -> E::Tail,
    ) -> Result<Block<E, S, (), E::Root>, Exhausted> {
        const { assert!(!mem::needs_drop::<E::Tail>()) };
        let mut memory = Uninit::try_new(extent)?;
        let (entries, heads, _, _) = memory.planes_mut();
        init(entries, &root);
        init(heads, tail);
        // SAFETY: the separate loops initialized each complete plane, including
        // Shapes whose root and tail lengths differ.
        Ok(unsafe { memory.finish(state, ()) })
    }
}

impl<E: Shape<Last = ()>> Uninit<E> {
    /// Initializes each root and auxiliary row together, then the separate tail.
    pub fn try_planes<S>(
        extent: E,
        state: S,
        root: impl Fn(usize) -> (E::Root, E::Extra),
        tail: impl Fn(usize) -> E::Tail,
    ) -> Result<Block<E, S, Initialized, E::Root>, Exhausted> {
        const {
            assert!(!mem::needs_drop::<E::Tail>());
            assert!(!mem::needs_drop::<E::Extra>());
        };
        let mut memory = Uninit::try_new(extent)?;
        let (entries, heads, extra, _) = memory.planes_mut();
        pair(entries, extra, |index| {
            let (value, aux) = root(index);
            (mem::MaybeUninit::new(value), aux)
        });
        init(heads, tail);
        // SAFETY: all three complete planes are initialized; the marker retains
        // auxiliary initialization while its location is reconstructed from Shape.
        Ok(unsafe { memory.finish(state, Initialized) })
    }
}

impl<E: Shape<Last = ()>, S> Block<E, S, Initialized, E::Root> {
    pub fn values(&self) -> &[E::Extra] {
        // SAFETY: Shape retains this initialized plane's complete allocation offset.
        let extra = unsafe { self.as_ptr().byte_add(self.extent.extra()).cast() };
        // SAFETY: the initialized plane has the exact root length and owner borrow.
        unsafe { slice::from_raw_parts(extra, self.extent.len()) }
    }
}

impl<E: Rows<Tail = mem::MaybeUninit<T>>, T> Uninit<E> {
    pub fn try_parts<S>(
        extent: E,
        state: S,
        init: impl Fn(usize) -> (E::Extra, E::Last),
    ) -> Result<Block<E, S, (ptr::NonNull<E::Extra>, ptr::NonNull<E::Last>)>, Exhausted> {
        const {
            assert!(!mem::needs_drop::<E::Extra>());
            assert!(!mem::needs_drop::<E::Last>());
        };
        let mut memory = Uninit::try_new(extent)?;
        let (_, _, extra, last) = memory.planes_mut();
        pair(extra, last, |index| {
            let (entry, value) = init(index);
            (mem::MaybeUninit::new(entry), value)
        });
        let extra = (
            ptr::NonNull::from(extra).cast(),
            ptr::NonNull::from(last).cast(),
        );
        // SAFETY: both equal-length auxiliary planes were fully initialized;
        // root and tail remain MaybeUninit and the pointers retain their owner.
        Ok(unsafe { memory.finish(state, extra) })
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
        self.parts_mut().1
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

impl<E: Rows, S>
    Block<E, S, (ptr::NonNull<E::Extra>, ptr::NonNull<E::Last>), mem::MaybeUninit<E::Root>>
{
    pub fn extra(&self) -> (&[E::Extra], &[E::Last]) {
        // SAFETY: the `(NonNull<E::Extra>, NonNull<E::Last>)` state is produced
        // only by `try_parts`, which initialized both equal-length auxiliary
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
