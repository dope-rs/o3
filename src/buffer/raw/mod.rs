use std::{convert::Infallible, marker, mem::MaybeUninit, num::NonZero, ops};

use crate::{
    base::num::bounded::{self, sealed::nonzero_usize},
    buffer::{
        self,
        bytes::bounded::MAX,
        pool::owners,
        resident::{Kind, State, staging},
        segments::{
            self,
            scatter::{self, Take},
        },
        storage::{self, provided, range::Error, sealed},
        write::{self, consume::scope},
    },
    mem::{self, Rejected, rc},
};

mod chunks;
mod input;
mod length;
mod limit;
mod output;
mod policy;
mod retained;
mod slices;

pub use chunks::Chunks;
pub use input::Input;
pub use length::Length;
pub use limit::Limit;
pub use output::Output;
pub(in crate::buffer) use output::{Exclusive, Prefix};
pub use policy::Policy;
pub(in crate::buffer) use policy::{Header, Heap, Window};
pub use retained::Retained;
pub use slices::Slices;
pub(in crate::buffer) use slices::Transfer;

/// # Safety
/// The Source contract holds and `AsRef` exposes that exact initialized range.
/// Consumption must advance exactly the proved prefix and preserve the remaining bytes.
pub unsafe trait Consume: AsRef<[u8]> {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>);
}

unsafe impl<P> Consume for staging::Buf<'_, P> {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>) {
        staging::Buf::advance(prefix);
    }
}

/// One owner edge that can retain the same backing independently.
/// # Safety
/// `try_retain` preserves backing identity, access, and branded lifetimes.
pub unsafe trait Retain: Sized {
    fn try_retain(&self) -> Result<Self, rc::Error>;
}

unsafe impl Retain for State<'_> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        Ok(Self(match &self.0 {
            Kind::Slice => Kind::Slice,
            Kind::Owned(owner) => Kind::Owned(owner.try_retain()?),
            Kind::Static => Kind::Static,
            Kind::Resident(owner) => Kind::Resident(owner.try_retain()?),
            Kind::Accounted(owner) => Kind::Accounted(owner.try_retain()?),
            Kind::Provided(owner) => Kind::Provided(owner.try_retain()?),
            Kind::Fixed(owner) => Kind::Fixed(owner.try_retain()?),
        }))
    }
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
        unsafe { sealed::present(self) }
    }
}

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
/// Shared access preserves the visible range, backing and contents until mutation.
/// Projection applies the proved range and preserves the owner's empty-storage policy.
pub unsafe trait Store: AsRef<[u8]> + Sized {
    fn advance<const MAX: u32>(prefix: Input<&mut Self, scope::Prefix<MAX>>) {
        Self::project(input::suffix(prefix));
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

/// # Safety
/// Release the same backing once after all access ends; static dimensions match its Header/Slot geometry.
/// COUNTED is true whenever a live Span can share its slot before consuming publication.
pub unsafe trait Backing {
    const COUNTED: bool = false;
    const SLOTS: Option<u32> = None;
    const CAPACITY: Option<NonZero<u32>> = None;

    /// # Safety
    /// `core` must be the terminal allocation edge for this backing kind.
    unsafe fn release<S>(core: owners::raw::Ptr<Self, S>)
    where
        Self: Sized,
    {
        // SAFETY: the caller transfers this backing's terminal allocation edge.
        unsafe { core.deallocate() };
    }
}

pub(in crate::buffer) fn select<const SUFFIX: bool, S: Store>(
    input: Input<&mut S, (usize, usize)>,
) -> usize {
    let (start, rest) = input.proof;
    let proof = if SUFFIX {
        start..start + rest
    } else {
        0..start
    };
    S::project(Input {
        source: input.source,
        proof,
    });
    start
}

pub(in crate::buffer) fn select_max<const SUFFIX: bool, S: Store>(
    source: &mut S,
    max: usize,
) -> usize {
    let end = source.as_ref().len();
    let start = max.min(end);
    select::<SUFFIX, _>(Input {
        source,
        proof: (start, end - start),
    })
}

pub(in crate::buffer) fn strict_prefix<S: Retained>(
    source: &mut S,
    amount: usize,
) -> Option<usize> {
    let len = source.as_ref().len();
    let left = amount.checked_sub(len);
    if left.is_none() {
        S::restrict(Input {
            source,
            proof: amount..len,
        });
    }
    left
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
    ) -> provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, provided::raw::Open, ()>>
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
/// Keep inputs stable and disjoint. Never read uninitialized bytes, deinitialize live backing or retain access.
/// Unit initializes the full output. A usize reports the initialized prefix length within the admitted extent.
pub unsafe trait Initializer<R = ()> {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// `target.len()` equals this unchanged source's previously admitted `len()`.
    unsafe fn initialize(self, target: &mut write::Output) -> R;
}

// SAFETY: the immutable array borrow keeps its N initialized bytes unchanged.
unsafe impl<const N: usize> Initializer for &[u8; N] {
    fn len(&self) -> usize {
        N
    }

    unsafe fn initialize(self, target: &mut write::Output) {
        // SAFETY: the caller supplies this source's exact disjoint output extent.
        unsafe { Transfer::copy_to(self.as_slice(), target.as_mut_ptr()) };
    }
}

/// The exact length and exclusive source of a possible strict cut.
pub struct Cuttable<'a, 'd> {
    source: &'a mut segments::raw::Data<'d, (), Infallible>,
    whole: NonZero<usize>,
}

impl<'a, 'd> From<&'a mut segments::raw::Data<'d, (), Infallible>> for Cuttable<'a, 'd> {
    fn from(source: &'a mut segments::raw::Data<'d, (), Infallible>) -> Self {
        let whole = source.len();
        Self { source, whole }
    }
}

impl<'a, 'd> Cuttable<'a, 'd> {
    pub fn source(&self) -> &segments::raw::Data<'d, (), Infallible> {
        self.source
    }

    pub fn whole(&self) -> NonZero<usize> {
        self.whole
    }

    /// Leaves a whole source untouched when the limit covers it.
    pub fn cut_before<const N: usize>(
        self,
        limit: NonZero<usize>,
    ) -> Option<segments::raw::Cut<'a, 'd, N>> {
        const { assert!(N <= 1) };
        if limit >= self.whole {
            return None;
        }
        // SAFETY: this exclusive loan still owns the measured bytes and the prefix is strict.
        Some(unsafe { self.source.cut(limit) })
    }
}

/// One proven non-empty span borrowed from its source.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Chunk<'data, const MAX: usize = { usize::MAX }> {
    bytes: &'data [u8],
}

impl<'data, const MAX: usize> Chunk<'data, MAX> {
    /// Retains one exact initialized span from its original immutable borrow.
    ///
    /// # Safety
    /// `bytes` is non-empty and `bytes.len() <= MAX`.
    pub unsafe fn new(bytes: &'data [u8]) -> Self {
        Self { bytes }
    }

    pub fn prefix<const N: usize, const END: u32>(
        source: &'data [u8; N],
        len: bounded::raw::NonZeroU32<1, END>,
    ) -> Self {
        const { assert!(END as usize <= N && END as usize <= MAX) };
        Self {
            bytes: unsafe { source.get_unchecked(..len.into_usize()) },
        }
    }

    pub const fn len32<const END: u32>(&self) -> bounded::raw::NonZeroU32<1, END> {
        const { assert!(MAX <= END as usize) };
        unsafe {
            bounded::raw::NonZeroU32::from_proven(NonZero::new_unchecked(self.bytes.len() as u32))
        }
    }

    pub fn copy_to<const N: usize>(&self, output: &mut [u8; N]) {
        const { assert!(MAX <= N) };
        unsafe { Transfer::copy_to(self.bytes, output.as_mut_ptr()) }
    }

    pub const fn bytes(&self) -> &'data [u8] {
        self.bytes
    }

    pub const fn len(&self) -> bounded::NonZeroUsize<1, MAX> {
        // SAFETY: construction proves the retained span is non-empty and bounded by MAX.
        unsafe { nonzero_usize(self.bytes.len()) }
    }
}

impl<'a, T: AsRef<[u8]>> From<&'a storage::NonEmpty<T>> for Chunk<'a> {
    fn from(owner: &'a storage::NonEmpty<T>) -> Self {
        Self {
            bytes: owner.as_ref(),
        }
    }
}

const _: () = {
    assert!(size_of::<Chunk<'static>>() == size_of::<&[u8]>());
    assert!(size_of::<Option<Chunk<'static>>>() == size_of::<&[u8]>());
};
/// # Safety
/// Each step consumes exactly the returned span, between one byte and the cap.
/// Remaining length and the immutable `'data` borrow stay exact across steps.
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

    /// Advances by exactly one nonempty span of at most the admitted cap.
    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'data, Self, MAX>,
    ) -> Chunk<'data, MAX>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeError {
    Empty,
    Overflow(bounded::Overflow<{ MAX as u32 }>),
}

/// # Safety
/// Capacity and backing stay stable. Spare is the exclusive suffix from the initialized length to capacity.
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
