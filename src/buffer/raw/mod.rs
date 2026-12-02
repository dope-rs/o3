use std::{
    cell::Cell,
    convert, marker,
    mem::{MaybeUninit, size_of, take},
    num::NonZero,
    ops, ptr,
    slice::{from_raw_parts, from_raw_parts_mut},
};

use crate::{
    base::{Either, num::bounded},
    buffer,
    buffer::{
        bytes::scope::Range,
        pool::{self, owners, state},
        resident,
        segments::{self, queue, scatter::Take},
        storage::{self, provided, range::Error, regions},
        write::consume::{self, scope},
    },
    mem::{self, Rejected, rc},
};
mod seal;
pub(in crate::buffer) use seal::Seal;
mod sealed;
pub(in crate::buffer) use sealed::Sealed;
mod transfer;
pub(in crate::buffer) use transfer::Transfer;
mod slices;
pub use slices::Slices;
mod store;

/// # Safety
/// The Source contract holds and `AsRef` exposes that exact initialized range.
/// Consumption must advance exactly the proved prefix and preserve the remaining bytes.
pub unsafe trait Consume: AsRef<[u8]> {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>);
}

// SAFETY: admission retains this exact initialized slice exclusively.
unsafe impl Consume for &mut [u8] {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>) {
        let (target, end) = prefix.into_parts();
        let bytes = take(target);
        // SAFETY: the source-bound end is within this unchanged slice.
        *target = unsafe { bytes.get_unchecked_mut(end.count().get() as usize..) };
    }
}

/// One owner edge that can retain the same backing independently.
/// # Safety
/// `try_retain` preserves backing identity, access, and branded lifetimes.
pub unsafe trait Retain: Sized {
    fn try_retain(&self) -> Result<Self, rc::Error>;
}

// SAFETY: cloning this counted edge preserves its target, access, and lifetime.
unsafe impl<T: mem::raw::Target> Retain for mem::raw::Owner<T> {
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
        let skipped = Scatter::remaining(&cursor).checked_sub(N)?;
        Take::<_>::new(&mut cursor, skipped).finish();
        let mut output = [0; N];
        let source = Take::<_>::new(&mut cursor, usize::MAX);
        // SAFETY: admission and exact traversal leave N bytes in the retained
        // source, disjoint from this exclusive array of the same length.
        unsafe {
            IteratorExt::copy_to(source.map(|chunk| chunk.bytes()), output.as_mut_ptr());
        }
        Some(output)
    }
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
        vacant: provided::raw::Vacant<'d, T, (), &'d Self>,
        item: T,
    ) -> provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, ()>>
    where
        Self: Sized,
    {
        // SAFETY: the caller admitted this unique item for the vacancy's fixed context.
        unsafe { vacant.insert_fixed(item) }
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

/// Exclusive initialized suffix retained through its output operation.
pub struct Output<'a, L = pool::Layout>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    target: &'a mut pool::Span<owners::Plain<L>, pool::Owned, state::Initialized>,
}

impl<'a, L> From<&'a mut pool::Span<owners::Plain<L>, pool::Owned, state::Initialized>>
    for Output<'a, L>
where
    owners::Plain<L>: Backing,
{
    fn from(target: &'a mut pool::Span<owners::Plain<L>, pool::Owned, state::Initialized>) -> Self {
        Self { target }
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
pub unsafe trait Source: AsRef<[u8]> {
    /// # Safety
    /// The bounds lie within this unchanged source's initialized bytes.
    unsafe fn view(&self, bounds: ops::Range<usize>) -> buffer::View<'_, Self> {
        buffer::View {
            source: self,
            // SAFETY: the caller admits this range of the retained source.
            proof: unsafe { self.as_ref().get_unchecked(bounds) },
        }
    }

    /// # Safety
    /// This source's complete unchanged visible range is valid UTF-8.
    unsafe fn into_str(self) -> storage::Str<Self>
    where
        Self: Sized,
    {
        // SAFETY: the caller proved UTF-8 for this complete immutable source.
        unsafe { storage::Str::new(self) }
    }

    /// # Safety
    /// This source's unchanged initialized extent is nonempty.
    unsafe fn nonempty(self) -> storage::NonEmpty<Self>
    where
        Self: Sized,
    {
        // SAFETY: the caller proved nonemptiness on this retained source.
        unsafe { storage::NonEmpty::assume(self) }
    }
}

// SAFETY: the stronger cursor contract requires this stable-source contract.
unsafe impl<T: buffer::raw::Consume> Source for T {}

// SAFETY: this immutable borrow preserves the owner's visible range and contents.
unsafe impl Source for &storage::Shared {}

// SAFETY: shared access through this exclusive loan preserves the owner's range and contents.
unsafe impl Source for &mut storage::Shared<resident::State<'_>> {}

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
/// Retain source borrows and stable `len`; initialize the complete target once.
/// Never read uninitialized output, retain its access, or invalidate source borrows.
pub unsafe trait Initializer {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// `target.len()` equals this unchanged source's previously admitted `len()`.
    unsafe fn initialize(self, target: &mut [MaybeUninit<u8>]);
}

// SAFETY: the immutable array borrow keeps its N initialized bytes unchanged.
unsafe impl<const N: usize> Initializer for &[u8; N] {
    fn len(&self) -> usize {
        N
    }

    unsafe fn initialize(self, target: &mut [MaybeUninit<u8>]) {
        // SAFETY: the caller supplies this source's exact disjoint output extent.
        unsafe {
            target
                .as_mut_ptr()
                .cast::<u8>()
                .copy_from_nonoverlapping(self.as_ptr(), N)
        };
    }
}

pub(in crate::buffer) use store::{Header, Heap};

mod limit;
pub use limit::Limit;
mod input;
pub use input::Input;

/// One proven non-empty span borrowed from its source.
#[repr(transparent)]
pub struct Chunk<'data, const MAX: usize = { usize::MAX }> {
    bytes: &'data [u8],
}

/// # Safety
/// The initialized range at `pointer.add(start)` stays retained for `'a`, without
/// overlapping exclusive access, and satisfies every `from_raw_parts` requirement.
pub(in crate::buffer) unsafe fn range<'a>(
    pointer: *const u8,
    start: usize,
    len: usize,
) -> &'a [u8] {
    // SAFETY: the caller proved this exact initialized subrange of one allocation.
    unsafe { from_raw_parts(pointer.add(start), len) }
}

/// # Safety
/// As [`range`], with exclusive access for `'a` and every `from_raw_parts_mut` requirement.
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

    pub const fn len(&self) -> bounded::NonZeroUsize<1, MAX> {
        // SAFETY: construction proves the retained span is non-empty and bounded by MAX.
        unsafe { bounded::raw::nonzero_usize(self.bytes.len()) }
    }
}

const _: () = {
    assert!(size_of::<Chunk<'static>>() == size_of::<&[u8]>());
    assert!(size_of::<Option<Chunk<'static>>>() == size_of::<&[u8]>());
};

/// Copies a finite sequence into one admitted exclusive destination.
pub trait IteratorExt<'a>: IntoIterator<Item = &'a [u8]> + Sized {
    /// # Safety
    /// The byte sum fits `isize`; target is nonnull and writable in one allocation (dangling for zero).
    /// Sources stay valid and disjoint; iteration neither accesses nor invalidates the target.
    unsafe fn copy_to(self, target: *mut u8) {
        let mut offset = 0;
        for source in self {
            // SAFETY: the caller retains this source and its complete disjoint destination.
            unsafe { Transfer::copy_to(source, target.add(offset)) };
            offset += source.len();
        }
    }
}

impl<'a, I: IntoIterator<Item = &'a [u8]>> IteratorExt<'a> for I {}

/// # Safety
/// Shared access preserves the visible range, backing and contents until mutation.
/// Projection applies the proved range and preserves the owner's empty-storage policy.
pub unsafe trait Store: AsRef<[u8]> + Sized {
    fn advance<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>) {
        let (source, consumed) = prefix.into_parts();
        let end = source.as_ref().len();
        // SAFETY: this admitted total prefix still retains the exact exclusive source.
        Self::project(unsafe { Input::from_parts(source, consumed.count().get() as usize..end) });
    }

    /// Returns a canonical empty owner, or `None` to restrict the current owner
    /// according to its own empty-storage policy.
    /// A returned owner must expose no bytes and require no allocation.
    fn empty() -> Option<Self> {
        None
    }

    fn project(slice: Input<&mut Self, ops::Range<usize>>) {
        if slice.proof.is_empty()
            && let Some(empty) = Self::empty()
        {
            *slice.source = empty;
            return;
        }
        Self::restrict(slice);
    }

    fn try_project(mut self, bounds: ops::Range<usize>) -> Result<Self, Rejected<Self, Error>> {
        match Input::try_select(&mut self, bounds) {
            Ok(slice) => {
                Self::project(slice);
                Ok(self)
            }
            Err(error) => Err(Rejected::new(self, error)),
        }
    }

    /// Applies the selected extent. Nonempty selections must retain their original
    /// backing; empty selections preserve this owner's empty-storage policy.
    fn restrict(slice: Input<&mut Self, ops::Range<usize>>);
}

// SAFETY: the exclusive slice retains its initialized range and original borrow.
unsafe impl Store for &mut [u8] {
    fn empty() -> Option<Self> {
        Some(&mut [])
    }

    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        let (target, range) = slice.into_parts();
        let bytes = take(target);
        // SAFETY: this admitted range belongs to the unchanged exclusive slice.
        *target = unsafe { bytes.get_unchecked_mut(range) };
    }
}

// SAFETY: shared Vec access preserves its bytes; projection keeps its allocation.
unsafe impl Store for Vec<u8> {
    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        let (target, range) = slice.into_parts();
        let len = range.end - range.start;
        let bounds = range;
        if bounds.start != 0 {
            let pointer = target.as_mut_ptr();
            // SAFETY: the retained selection proves this initialized range;
            // copying to its prefix stays in the same allocation and may overlap.
            unsafe { ptr::copy(pointer.add(bounds.start), pointer, len) };
        }
        target.truncate(len);
    }
}

/// # Safety
/// Release the same backing once after all access ends; static dimensions match its Header/Slot geometry.
/// COUNTED is true whenever a live Span can share its slot before consuming publication.
pub unsafe trait Backing {
    type Link: Clone;

    const COUNTED: bool = false;
    const SLOTS: Option<u32> = None;
    const CAPACITY: Option<NonZero<u32>> = None;

    /// # Safety
    /// `core` must be the terminal allocation edge for this backing kind.
    unsafe fn release<S>(core: owners::Ptr<Self, S>)
    where
        Self: Sized,
    {
        // SAFETY: the caller transfers this backing's terminal allocation edge.
        unsafe { core.deallocate() };
    }
}

// SAFETY: Plain pool allocations contain no resident account table.
unsafe impl Backing for owners::Plain {
    type Link = ();
}

// SAFETY: Fixed admission binds both dimensions to this plain allocation.
unsafe impl<const SLOTS: usize, const CAPACITY: usize> Backing
    for owners::Plain<pool::Fixed<SLOTS, CAPACITY>>
{
    type Link = ();

    const SLOTS: Option<u32> = Some(SLOTS as u32);
    const CAPACITY: Option<NonZero<u32>> = NonZero::new(CAPACITY as u32);
}

// SAFETY: Width admission binds this capacity to every plain allocation it issues.
unsafe impl<const CAPACITY: usize> Backing for owners::Plain<pool::Width<CAPACITY>> {
    type Link = ();

    const CAPACITY: Option<NonZero<u32>> = NonZero::new(CAPACITY as u32);
}
// SAFETY: Resident preserves the lifetime-bound form of an accounted pool.
unsafe impl<'d> Backing for owners::Resident<'d> {
    type Link = Cell<u32>;

    const COUNTED: bool = true;

    unsafe fn release<S>(core: owners::Ptr<Self, S>) {
        // SAFETY: the terminal resident edge retains the exact table lifetime.
        unsafe { core.uncharge() };
        // SAFETY: the charge is returned before its terminal allocation is freed.
        unsafe { core.deallocate() };
    }
}

pub trait Policy: Copy {
    type Failure;
    type Debit: Into<Self>;

    fn available(self) -> usize;

    fn try_acquire(self, amount: NonZero<u32>) -> Result<Self::Debit, Self::Failure>;

    /// # Safety
    /// Own this policy's terminal header allocation and its exact capacity debit.
    unsafe fn deallocate(self, pointer: ptr::NonNull<u8>, capacity: NonZero<u32>);
}

impl Policy for () {
    type Failure = convert::Infallible;
    type Debit = ();

    fn available(self) -> usize {
        usize::MAX
    }

    fn try_acquire(self, _: NonZero<u32>) -> Result<Self::Debit, Self::Failure> {
        Ok(())
    }

    unsafe fn deallocate(self, pointer: ptr::NonNull<u8>, capacity: NonZero<u32>) {
        // SAFETY: this terminal plain header retains its exact original allocation.
        unsafe { Header::<Self>::free(pointer.cast(), capacity) };
    }
}

/// # Safety
/// Capacity and backing stay stable through access; the initialized prefix fits and spare is exclusive.
/// Truncation keeps min(len, current_len); completion extends by exactly amount after external access ends.
pub unsafe trait Target: AsRef<[u8]> {
    fn capacity(&self) -> usize;
    fn truncate(&mut self, len: usize);

    /// # Safety
    /// Writes may initialize bytes, but must never deinitialize the backing.
    unsafe fn spare(&mut self) -> &mut [MaybeUninit<u8>];

    /// # Safety
    /// Native access ended and initialized `amount` bytes of this unchanged suffix.
    unsafe fn complete(&mut self, amount: usize);

    /// # Safety
    /// The initialized prefix fits capacity and all external access has ended.
    unsafe fn set_len(&mut self, len: usize);
}

/// # Safety
/// Moving the owner preserves the exclusive allocation and its capacity.
unsafe trait Stable: Exclusive + AsRef<[u8]> {}

// SAFETY: moving the owned allocation preserves its backing and capacity.
unsafe impl Stable for storage::Owned {}

// SAFETY: moving the charged owner does not move or resize its heap.
unsafe impl Stable for storage::Owned<resident::Budget<'_>> {}

// SAFETY: Span retains stable slot storage; Exclusive excludes live prefix aliases.
unsafe impl<K: Backing, S: state::State> Stable for pool::Span<K, pool::Owned, S> where
    Self: Exclusive
{
}

// SAFETY: the stable backing and exclusive prefix remain paired through native completion.
unsafe impl<T: Stable> Target for T {
    fn capacity(&self) -> usize {
        Exclusive::capacity(self) as usize
    }

    fn truncate(&mut self, len: usize) {
        Length::truncate(self.len_mut(), len);
    }

    unsafe fn spare(&mut self) -> &mut [MaybeUninit<u8>] {
        self.spare_parts().1
    }

    unsafe fn complete(&mut self, amount: usize) {
        *self.len_mut() += amount as u32;
    }

    unsafe fn set_len(&mut self, len: usize) {
        *self.len_mut() = len as u32;
    }
}

/// Retained bytes that narrow without copying their payload.
/// # Safety
/// Shared access preserves the range, and consuming advances its exact prefix.
pub unsafe trait Segment:
    Seal + Source + Store + consume::Consume + buffer::Residency
{
    /// # Safety
    /// Preserve this owner's exact initialized extent and its original backing.
    unsafe fn extent(&mut self) -> &mut regions::Extent;

    fn try_share(view: &storage::NonEmpty<buffer::View<'_, Self>>) -> Result<Self, rc::Error>;

    fn try_clone(&self) -> Result<Self, rc::Error> {
        buffer::View::new(self).try_retain()
    }

    fn try_get(&self, range: ops::Range<usize>) -> Result<Option<Self>, rc::Error> {
        buffer::View::new(self)
            .get(range)
            .map(buffer::View::<Self>::try_retain)
            .transpose()
    }

    /// Retains an in-bounds owner subrange without copying its payload.
    /// # Safety
    /// `range` must lie within the owner's visible bytes.
    unsafe fn try_project(&self, range: ops::Range<usize>) -> Result<Self, rc::Error> {
        // SAFETY: the caller admits this range of the unchanged owner.
        unsafe { Source::view(self, range) }.try_retain()
    }

    /// Retains at most `limit` leading bytes without copying the payload.
    fn prefix(mut self, limit: usize) -> Self {
        Range::select_max::<false, _>(&mut self, limit);
        self
    }

    /// Splits off at most `limit` visible bytes without copying the payload.
    fn try_split(mut self, limit: usize) -> Result<(Self, Option<Self>), (rc::Error, Self)> {
        let Some(tail) = segments::Tail::new(&mut self, limit) else {
            return Ok((self, None));
        };
        let prefix = match tail.try_commit() {
            Ok(result) => result,
            Err(error) => return Err((error, self)),
        };
        Ok((prefix, Some(self)))
    }

    /// Removes at most `amount` visible bytes without copying the payload.
    fn suffix(mut self, amount: usize) -> Option<Self> {
        segments::Tail::new(&mut self, amount)?.commit();
        Some(self)
    }
}

/// Exact-progress traversal over one immutable scattered source.
///
/// # Safety
/// Progress, cap, remaining length, and `'data` must all be exact.
pub unsafe trait Scatter<'data> {
    fn remaining(&self) -> usize;

    /// Advances to an admitted byte offset in this exact cursor.
    fn seek(mut self, offset: usize) -> Option<Self>
    where
        Self: Sized,
    {
        if offset > self.remaining() {
            return None;
        }
        Take::<_>::new(&mut self, offset).finish();
        Some(self)
    }

    /// Borrows at most the requested number of remaining bytes.
    fn take_bytes(&mut self, limit: usize) -> Take<'_, 'data, Self>
    where
        Self: Sized,
    {
        Take::<_>::new(self, limit)
    }

    /// Advances by a nonempty prefix of the admitted remaining bytes.
    ///
    /// # Safety
    /// `cap <= self.remaining()` and `cap <= MAX`; output advances exactly `1..=cap` bytes.
    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> Chunk<'data, MAX>;
}

// SAFETY: the exclusive borrow delegates every observation and transition to
// the same exact cursor while preventing independent advancement of its state.
unsafe impl<'data, C: Scatter<'data> + ?Sized> Scatter<'data> for &mut C {
    fn remaining(&self) -> usize {
        C::remaining(self)
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> Chunk<'data, MAX> {
        // SAFETY: the borrowed cursor has the exact state specified by the caller.
        unsafe { C::advance(self, cap) }
    }
}

// SAFETY: the slice lifetime is the source lifetime, and advancing can only
// replace it with an exact suffix of the same allocation.
unsafe impl<'data> Scatter<'data> for &'data [u8] {
    fn remaining(&self) -> usize {
        self.len()
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> Chunk<'data, MAX> {
        // SAFETY: the caller proves cap <= this slice's length.
        let (bytes, suffix) = unsafe { self.split_at_unchecked(cap.get()) };
        *self = suffix;
        // SAFETY: nonzero cap <= MAX proves a nonempty bounded prefix,
        // and bytes retains the source slice lifetime.
        unsafe { Chunk::new(bytes) }
    }
}

// SAFETY: the active variant retains one complete cursor unchanged. Each
// operation forwards the same exact remaining-byte proof to that cursor.
unsafe impl<'a, L, R> Scatter<'a> for Either<L, R>
where
    L: Scatter<'a>,
    R: Scatter<'a>,
{
    fn remaining(&self) -> usize {
        match self {
            Self::Left(cursor) => cursor.remaining(),
            Self::Right(cursor) => cursor.remaining(),
        }
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> Chunk<'a, MAX> {
        match self {
            // SAFETY: the active cursor retains the admitted remaining bytes.
            Self::Left(cursor) => unsafe { cursor.advance(cap) },
            // SAFETY: same proof as the left branch.
            Self::Right(cursor) => unsafe { cursor.advance(cap) },
        }
    }
}

const _: [(); 3 * size_of::<usize>()] = [(); size_of::<Either<&[u8], &[u8]>>()];

// SAFETY: the iterator retains one immutable queue and its exact bounded range.
unsafe impl<'a, T: Segment> Scatter<'a> for queue::Iter<'a, T> {
    fn remaining(&self) -> usize {
        self.remaining()
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> Chunk<'a, MAX> {
        // SAFETY: the raw cursor contract supplies the exact bounds for this
        // borrowed state, retained until the physical read completes.
        unsafe { self.next_chunk(cap) }
    }
}

unsafe impl<T: Segment> Chunks for queue::Slice<'_, T> {
    type Cursor<'data>
        = queue::Iter<'data, T>
    where
        Self: 'data;

    fn len(&self) -> usize {
        self.len()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        self.fragments()
    }

    fn cursor(&self, offset: usize) -> Option<Self::Cursor<'_>> {
        self.get(offset..self.len())
            .map(<queue::Slice<'_, T>>::fragments)
    }
}

unsafe impl<T: Segment> Chunks for queue::Fifo<T> {
    type Cursor<'data>
        = queue::Iter<'data, T>
    where
        Self: 'data;

    fn len(&self) -> usize {
        self.len()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        self.fragments()
    }

    fn cursor(&self, offset: usize) -> Option<Self::Cursor<'_>> {
        self.prefix(usize::MAX)
            .get(offset..self.len())
            .map(<queue::Slice<'_, T>>::fragments)
    }
}

/// # Safety
/// The nonnull initialized prefix stays immutable during shared access and satisfies all slice rules.
/// A nonempty prefix stays retained in one live allocation for the complete loan.
pub(in crate::buffer) unsafe trait Prefix {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32);

    fn as_slice(&self) -> &[u8] {
        let (pointer, len) = self.prefix();
        // SAFETY: the backend retains this exact initialized prefix for this borrow.
        unsafe { range(pointer.cast(), 0, len as usize) }
    }
}

/// # Safety
/// The exact Prefix fits capacity, a disjoint valid slice span retained exclusively through each mutable loan.
/// Pure projections preserve provenance, owner, length and capacity; writes and growth preserve these proofs.
pub(in crate::buffer) unsafe trait Exclusive: Prefix {
    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8>;

    fn len_mut(&mut self) -> &mut u32;

    fn capacity(&self) -> u32;

    fn remaining(&self) -> usize {
        (self.capacity() - self.prefix().1) as usize
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        let pointer = self.as_mut_ptr();
        let len = self.len_mut();
        // SAFETY: this exclusive owner retains its exact initialized prefix.
        unsafe { range_mut(pointer.cast(), 0, *len as usize) }
    }

    fn spare_parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        let capacity = self.capacity();
        let pointer = self.as_mut_ptr();
        let len = self.len_mut();
        let used = *len as usize;
        // SAFETY: the backend pairs this length word with its disjoint live
        // allocation, whose remaining suffix is exclusive and unpublished.
        let spare = unsafe { from_raw_parts_mut(pointer.add(used), capacity as usize - used) };
        (len, spare)
    }

    fn fill(&mut self, byte: u8) {
        let capacity = self.capacity();
        let pointer = self.as_mut_ptr();
        let len = self.len_mut();
        // SAFETY: this exclusive backend retains every unpublished byte,
        // and writing u8 initializes the complete remaining prefix.
        unsafe {
            pointer
                .add(*len as usize)
                .cast::<u8>()
                .write_bytes(byte, (capacity - *len) as usize);
        }
        *len = capacity;
    }
}

// SAFETY: shared access preserves the slice's exact range and contents.
unsafe impl Source for [u8] {}

// SAFETY: shared access preserves the array's complete range and contents.
unsafe impl<const N: usize> Source for [u8; N] {}

// SAFETY: the immutable borrow preserves the exact slice and its contents.
unsafe impl Source for &[u8] {}

// SAFETY: the immutable borrow preserves the exact array and its contents.
unsafe impl<const N: usize> Source for &[u8; N] {}

// SAFETY: shared access cannot mutate Vec; its Sink implementation only appends.
unsafe impl Source for Vec<u8> {}

// SAFETY: Vec's byte projection returns its existing initialized range unchanged.
unsafe impl Mutable for Vec<u8> {}

// SAFETY: reborrowing this exclusive slice preserves its descriptor and contents.
unsafe impl Mutable for &mut [u8] {}

pub trait Length: Sealed + marker::Copy {
    const MAX: usize;
    const ZERO: Self;

    fn from_usize(value: usize) -> Self;
    fn into_usize(self) -> usize;

    fn truncate(&mut self, len: usize) {
        if len < self.into_usize() {
            *self = Self::from_usize(len);
        }
    }
}

impl Length for u8 {
    const MAX: usize = u8::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for u16 {
    const MAX: usize = u16::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for u32 {
    const MAX: usize = u32::MAX as usize;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value as Self
    }

    fn into_usize(self) -> usize {
        self as usize
    }
}

impl Length for usize {
    const MAX: usize = usize::MAX;
    const ZERO: Self = 0;

    fn from_usize(value: usize) -> Self {
        value
    }

    fn into_usize(self) -> usize {
        self
    }
}
