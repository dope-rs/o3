use std::{
    marker, mem,
    num::NonZero,
    ops,
    slice::{from_raw_parts, from_raw_parts_mut},
};

use crate::{
    base::num,
    buffer,
    buffer::{
        pool::{self, owners, state},
        resident, segments,
        storage::provided,
    },
    mem::rc,
};
mod output;
pub use output::Target;
mod slices;
pub use slices::Slices;
mod store;
pub use store::Store;
mod segment;
pub(in crate::buffer) use segment::Seal;
pub use segment::Segment;
mod scatter;
pub use scatter::Scatter;
pub(in crate::buffer) use slices::{Exclusive, Prefix, SliceExt};

/// # Safety
/// The `buffer::raw::Source` contract must hold. `buffer::Source` must expose that same range.
/// Consumption must advance exactly the proved prefix and preserve the remaining bytes.
pub unsafe trait Consume: AsRef<[u8]> {
    fn consume<const MAX: u32>(prefix: Consumed<'_, Self, MAX>);
}

// SAFETY: admission retains this exact initialized slice exclusively.
unsafe impl Consume for &mut [u8] {
    fn consume<const MAX: u32>(prefix: Consumed<'_, Self, MAX>) {
        let (target, end) = prefix.into_parts();
        let bytes = mem::take(target);
        // SAFETY: the source-bound end is within this unchanged slice.
        *target = unsafe { bytes.get_unchecked_mut(end.count().get() as usize..) };
    }
}

// SAFETY: the view retains its immutable byte borrow and original source;
// consumption only selects the admitted suffix of that same borrow.
unsafe impl<S: ?Sized> Consume for buffer::View<'_, S> {
    fn consume<const MAX: u32>(prefix: Consumed<'_, Self, MAX>) {
        let (view, end) = prefix.into_parts();
        // SAFETY: the prefix owns the exact view and its validated bound.
        view.proof = unsafe { view.proof.get_unchecked(end.count().get() as usize..) };
    }
}

/// One owner edge that can retain the same backing independently.
/// # Safety
/// `try_retain` preserves backing identity, access, and branded lifetimes.
pub unsafe trait Retain: Sized {
    fn try_retain(&self) -> Result<Self, rc::Error>;
}

// SAFETY: cloning this counted edge preserves its target, access, and lifetime.
unsafe impl<T: crate::mem::raw::Target> Retain for crate::mem::raw::Owner<T> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        self.try_clone()
    }
}

// SAFETY: Some retains the same owner and lifetime; None retains no backing.
unsafe impl<T: Retain> Retain for Option<T> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        self.as_ref().map(T::try_retain).transpose()
    }
}

/// Retains a complete source whose UTF-8 was already validated.
/// # Safety
/// The source's entire unchanged visible range is valid UTF-8.
pub unsafe fn utf8<O: Source>(owner: O) -> buffer::storage::Str<O> {
    // SAFETY: the caller proves UTF-8 for this complete immutable source.
    unsafe { buffer::storage::Str::new(owner) }
}

/// # Safety
/// `owner` must expose a nonempty initialized extent retained by its Source contract.
pub unsafe fn nonempty<O: Source>(owner: O) -> buffer::storage::NonEmpty<O> {
    // SAFETY: the caller proves nonemptiness on this unchanged stable source.
    unsafe { buffer::storage::NonEmpty::assume(owner) }
}

/// # Safety
/// Preserve the owner, visible range, resident capacity, and owner lifetimes.
/// Allocate, copy, and clone nothing; do not introduce sharing.
pub unsafe trait Convert<T, const BRANCH: u8 = 0> {
    fn into(self) -> T;
}

// SAFETY: identity retains the complete original value and its byte storage.
unsafe impl<T> Convert<T> for T {
    fn into(self) -> T {
        self
    }
}

// SAFETY: Infallible has no values, so conversion cannot move owners or bytes,
// alter ranges or residency, or allocate, copy, clone or introduce sharing.
unsafe impl Convert<()> for std::convert::Infallible {
    fn into(self) {
        match self {}
    }
}

// SAFETY: the selected variant owns this unchanged value and its complete storage.
unsafe impl<L, R> Convert<crate::base::Either<L, R>, 1> for L {
    fn into(self) -> crate::base::Either<L, R> {
        crate::base::Either::Left(self)
    }
}

// SAFETY: the selected variant owns this unchanged value and its complete storage.
unsafe impl<L, R> Convert<crate::base::Either<L, R>, 2> for R {
    fn into(self) -> crate::base::Either<L, R> {
        crate::base::Either::Right(self)
    }
}

/// Immutable scattered bytes with an exact length and borrowed cursor.
///
/// # Safety
/// `chunks()` has `len()` remaining; offset cursors exist through the end.
pub unsafe trait Chunks {
    type Cursor<'data>: Scatter<'data>
    where
        Self: 'data;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize;
    fn chunks(&self) -> Self::Cursor<'_>;
    fn cursor(&self, offset: usize) -> Option<Self::Cursor<'_>> {
        Scatter::seek(self.chunks(), offset)
    }

    /// Copies an exact array-sized suffix without changing the retained source.
    fn suffix<const N: usize>(&self) -> Option<[u8; N]> {
        let mut cursor = self.chunks();
        let skipped = buffer::raw::Scatter::remaining(&cursor).checked_sub(N)?;
        segments::scatter::Take::new(&mut cursor, skipped).finish();
        let mut output = [0; N];
        let source = segments::scatter::Take::new(&mut cursor, usize::MAX);
        // SAFETY: admission and exact traversal leave N bytes in the retained
        // source, disjoint from this exclusive array of the same length.
        unsafe {
            buffer::raw::copy_slices(source.map(|chunk| chunk.bytes()), output.as_mut_ptr());
        }
        Some(output)
    }
}

/// An owned admission retaining its operation proof until storage accepts it.
/// # Safety
/// Move only the original owner; the projection must retain its lifetime and exactly `bytes()`.
pub unsafe trait Input<T> {
    fn bytes(&self) -> &[u8];
    fn into_item(self) -> (T, impl for<'a> FnOnce(&'a mut T) -> &'a mut [u8]);
}

/// Projects fixed-residency items admitted by their original native context.
pub trait Fixed<T> {
    fn resident(&self) -> NonZero<u32>;

    /// # Safety
    /// Own this context's unique item; its full retained backing fits `resident()`.
    /// Its prefix is initialized; `limit` is that ceiling and backing/layout live for `'a`.
    unsafe fn project<'a, 'id>(&'a self, item: &'a mut T, limit: Limit<'id>)
    -> Projection<'a, 'id>;

    /// # Safety
    /// Own its context's unique initialized item; full backing fits `resident()` and lives for `'d`.
    /// Its layout and `resident()` match this arena's unchanged layout and resident ceiling.
    unsafe fn insert<'d>(
        vacant: provided::Vacant<'d, T, (), &'d Self>,
        item: T,
    ) -> provided::Unique<'d, ()>
    where
        Self: Sized,
    {
        // SAFETY: the caller admitted this unique item for the vacancy's fixed context.
        unsafe { vacant.insert_fixed(item) }
    }
}

/// Exact arenas entered together with their external accounting generation.
/// # Safety
/// Roots must borrow their original arenas. The terminal must reclaim every item and charge.
pub unsafe trait Arenas: Unpin {
    type Roots<'d>: 'd
    where
        Self: 'd;

    /// # Safety
    /// Invoke the terminal once after all issued access ends, while every charged budget lives.
    unsafe fn enter(&mut self) -> (Self::Roots<'_>, impl FnOnce() + '_);
}

// SAFETY: disjoint owners retain their exact roots and terminate in reverse order.
unsafe impl<A: Arenas, B: Arenas> Arenas for (A, B) {
    type Roots<'d>
        = (A::Roots<'d>, B::Roots<'d>)
    where
        Self: 'd;

    unsafe fn enter(&mut self) -> (Self::Roots<'_>, impl FnOnce() + '_) {
        // SAFETY: the caller supplies the same generation and terminal ordering for both owners.
        let (first, finish) = unsafe { self.0.enter() };
        let (second, end) = unsafe { self.1.enter() };
        ((first, second), move || {
            end();
            finish();
        })
    }
}

/// A mutable projection proven to fit its resident byte ceiling.
#[repr(transparent)]
pub struct Projection<'a, 'id> {
    bytes: &'a mut [u8],
    operation: marker::PhantomData<fn(&'id mut ()) -> &'id mut ()>,
}

impl<'a> Projection<'a, '_> {
    pub(in crate::buffer) const fn into_inner(self) -> &'a mut [u8] {
        self.bytes
    }
}

/// Immutable UTF-8 in one exact allocation bound to its paying domain.
pub type Text<'d> = buffer::storage::Str<resident::Exact<'d>>;

/// Exclusive initialized suffix retained through its output operation.
pub struct Output<'a, L = pool::Layout>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    target: &'a mut pool::Span<owners::Plain<L>, pool::Owned, state::Initialized>,
}

impl<L> pool::Span<owners::Plain<L>, pool::Owned, state::Initialized>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn output(&mut self) -> Output<'_, L> {
        Output { target: self }
    }
}

impl<'a, L> Output<'a, L>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.target.capacity().get() as usize - self.target.len()
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        let (data, start) = buffer::raw::Prefix::prefix(self.target);
        // SAFETY: Initialized retains every byte of this exact exclusive suffix.
        unsafe { range_mut(data.cast(), start as usize, self.len()) }
    }

    /// # Safety
    /// The foreign operation must prove `len` fits this unchanged output.
    pub unsafe fn complete(self, len: NonZero<usize>) {
        *Exclusive::len_mut(self.target) += len.get() as u32;
    }
}

const _: () = assert!(size_of::<Output<'_>>() == size_of::<usize>());

/// # Safety
/// Shared access preserves its exact backing, range, and contents until exclusive mutation.
/// Writes preserve the initialized prefix; successful writes append their complete input.
pub unsafe trait Source: AsRef<[u8]> {}

/// Borrows an admitted range while retaining its original source.
/// # Safety
/// `range.start <= range.end <= source.as_ref().len()` at this unchanged origin.
pub unsafe fn view<S: Source + ?Sized>(
    source: &S,
    range: ops::Range<usize>,
) -> buffer::View<'_, S> {
    buffer::View {
        source,
        // SAFETY: the caller admits this subrange; Source preserves its borrow.
        proof: unsafe { source.as_ref().get_unchecked(range) },
    }
}

// SAFETY: the stronger cursor contract requires this stable-source contract.
unsafe impl<T: buffer::raw::Consume> Source for T {}

// SAFETY: this immutable borrow preserves the owner's visible range and contents.
unsafe impl Source for &buffer::storage::Shared {}

// SAFETY: shared access through this exclusive loan preserves the owner's range and contents.
unsafe impl Source for &mut buffer::resident::Shared<'_> {}

/// # Safety
/// `AsMut::as_mut` returns the full Source range with its pre-call pointer and length, unchanged after the loan.
/// The call changes no owner, descriptor, extent, or bytes; caller slice writes are allowed, and other exclusive operations retain their own contracts.
pub unsafe trait Mutable: Source + AsMut<[u8]> {}

/// # Safety
/// Every `provided::Mutable::try_take` implementation returns the exact requested prefix
/// and retains its disjoint suffix, contents, owner and lifetimes; failure changes nothing.
pub unsafe trait Split: Mutable {}

/// # Safety
/// Freezing retains the exact backing, initialized range, contents, owner and lifetimes.
/// It allocates, copies and clones nothing and introduces no sharing.
pub unsafe trait Freeze: Source + Sized {
    type Output: Source;

    fn freeze(self) -> Self::Output;
}

/// # Safety
/// Retain source borrows and stable `len`; initialize exactly that prefix once.
/// Never read uninitialized output, retain its access, or invalidate source borrows.
pub unsafe trait Initializer {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// `target` exclusively retains at least `self.len()` writable bytes.
    unsafe fn initialize(self, target: *mut mem::MaybeUninit<u8>);
}

pub use store::Backing;
pub(in crate::buffer) use store::{Debit, Header, Heap, Policy, Rc};

mod length;
pub use length::Length;
pub(in crate::buffer) use length::truncate;
mod limit;
pub use limit::Limit;
mod selection;
pub(in crate::buffer) use selection::Selection;
pub use selection::{Consumed, Slice};

/// One proven non-empty span borrowed from its source.
#[repr(transparent)]
pub struct Chunk<'data, const MAX: usize = { usize::MAX }> {
    bytes: &'data [u8],
}

/// Borrows exactly `len` initialized bytes at `start` of one allocation.
/// # Safety
/// `pointer.add(start)` must be valid. A nonempty selected range must contain
/// `len` initialized bytes in one allocation retained for `'a`, without
/// overlapping exclusive access. The nonnull selected pointer and extent must
/// satisfy [`from_raw_parts`], including its `isize` bound and empty-range rules.
pub(in crate::buffer) unsafe fn range<'a>(
    pointer: *const u8,
    start: usize,
    len: usize,
) -> &'a [u8] {
    // SAFETY: the caller proved this exact initialized subrange of one allocation.
    unsafe { from_raw_parts(pointer.add(start), len) }
}

/// Borrows the same initialized subrange exclusively.
///
/// # Safety
/// As [`range`], with exclusive access to the selected range for `'a`.
/// Other accesses during that loan must be disjoint; the selected pointer and
/// extent must satisfy [`from_raw_parts_mut`], including its empty-range rules.
pub(in crate::buffer) unsafe fn range_mut<'a>(
    pointer: *mut u8,
    start: usize,
    len: usize,
) -> &'a mut [u8] {
    // SAFETY: the caller proved this exact initialized subrange and its exclusive retention.
    unsafe { from_raw_parts_mut(pointer.add(start), len) }
}

impl<'data, const MAX: usize> Chunk<'data, MAX> {
    /// Retains one exact initialized span from its original immutable borrow.
    ///
    /// # Safety
    /// `bytes` is non-empty and `bytes.len() <= MAX`.
    pub unsafe fn new(bytes: &'data [u8]) -> Self {
        Self { bytes }
    }

    pub const fn bytes(&self) -> &'data [u8] {
        self.bytes
    }

    pub const fn len(&self) -> num::bounded::NonZeroUsize<1, MAX> {
        // SAFETY: construction proves the retained span is non-empty and bounded by MAX.
        unsafe { num::bounded::raw::nonzero_usize(self.bytes.len()) }
    }
}

const _: () = {
    assert!(mem::size_of::<Chunk<'static>>() == mem::size_of::<&[u8]>());
    assert!(mem::size_of::<Option<Chunk<'static>>>() == mem::size_of::<&[u8]>());
};

/// Copies slices consecutively without publishing a length.
///
/// # Safety
/// The finite source sequence's total length must fit `isize` without overflow.
/// `target` must be nonnull and retain exclusive writable storage for that range
/// in one allocation; an aligned dangling pointer is allowed for a zero total.
/// Sources must remain valid and disjoint from the entire destination throughout
/// the call. Iterator callbacks must preserve these conditions and must not
/// access the destination.
pub unsafe fn copy_slices<'a>(sources: impl IntoIterator<Item = &'a [u8]>, target: *mut u8) {
    let mut offset = 0;
    for source in sources {
        // SAFETY: the caller retains all sources and their complete disjoint target.
        unsafe { source.copy_to(target.add(offset)) };
        offset += source.len();
    }
}
