use std::{mem, num::NonZero, ops};

use crate::{
    base::num::bounded,
    buffer::{
        self,
        bytes::{
            bounded::{MAX, Value},
            window::{Cursor, Snapshot},
        },
        hold, resident,
        storage::{self, inline::Bytes, provided, range, sealed},
        write::consume,
    },
    mem::{Rejected, rc},
};
use consume::{
    Consume as _,
    scope::{Error, Prefix},
};

/// One source and the proof admitted against that source.
#[must_use]
#[repr(C)]
#[derive(Debug)]
pub struct Input<S, P = ()> {
    pub(in crate::buffer::raw) source: S,
    pub(in crate::buffer::raw) proof: P,
}

impl<'a, R> From<&'a mut R> for Input<&'a mut R> {
    fn from(source: &'a mut R) -> Self {
        Self { source, proof: () }
    }
}

impl<'a, 'w, 'f, const N: usize> TryFrom<(&'a mut Cursor<'w, 'f, N>, ops::RangeTo<usize>)>
    for Input<&'a mut Cursor<'w, 'f, N>, ops::RangeTo<usize>>
{
    type Error = Rejected<&'a mut Cursor<'w, 'f, N>, consume::Error>;

    fn try_from(
        (source, proof): (&'a mut Cursor<'w, 'f, N>, ops::RangeTo<usize>),
    ) -> Result<Self, Self::Error> {
        if let Err(error) = consume::Error::check(proof.end, source.remaining()) {
            return Err(Rejected::new(source, error));
        }
        Ok(Self { source, proof })
    }
}

impl<'a, 'w, 'f, const N: usize> From<Input<&'a mut Cursor<'w, 'f, N>, ops::RangeTo<usize>>>
    for &'a mut Cursor<'w, 'f, N>
{
    fn from(input: Input<&'a mut Cursor<'w, 'f, N>, ops::RangeTo<usize>>) -> Self {
        let Input { source, proof } = input;
        match source {
            Cursor::Borrowed((_, bytes)) => {
                let mut view = buffer::View::new(*bytes);
                buffer::raw::Store::restrict(Input {
                    source: &mut view,
                    proof: proof.end..bytes.len(),
                });
                *bytes = view.as_slice();
            }
            Cursor::Buffered(window) => Snapshot::consume(Input {
                source: window,
                proof,
            }),
        }
        source
    }
}

// SAFETY: consuming a prefix of the same bounded source cannot enlarge its extent.
unsafe impl<T: buffer::raw::Consume> buffer::raw::Consume for Value<T> {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, Prefix<MAX>>) {
        T::consume(Input {
            source: &mut prefix.source.0,
            proof: prefix.proof,
        });
    }
}

// SAFETY: the affine input preserves the bounds of the exact inner owner's selection.
unsafe impl<T: buffer::raw::Store> buffer::raw::Store for Value<T> {
    fn empty() -> Option<Self> {
        T::empty().map(Self)
    }

    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        T::restrict(Input {
            source: &mut slice.source.0,
            proof: slice.proof,
        });
    }
}

impl<T: buffer::raw::Store> Input<&mut Value<T>> {
    pub fn discard(
        self,
        limit: bounded::raw::U32<0, { MAX as u32 }>,
    ) -> Option<bounded::raw::U32<0, { MAX as u32 }>> {
        let len = bounded::raw::U32::from(&*self.source);
        let left = limit.checked_sub(len);
        let proof = if left.is_some() {
            0..0
        } else {
            limit.into_usize()..len.into_usize()
        };
        buffer::raw::Store::project(Input {
            source: self.source,
            proof,
        });
        left
    }
}

// SAFETY: advancing or restricting this view only narrows its source borrow.
unsafe impl<S: ?Sized> buffer::raw::Consume for buffer::View<'_, S> {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, Prefix<MAX>>) {
        buffer::raw::Store::advance(prefix);
    }
}

// SAFETY: this range is admitted for the unchanged view's initialized bytes.
unsafe impl<S: ?Sized> buffer::raw::Store for buffer::View<'_, S> {
    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        let view = slice.source;
        view.proof = unsafe { view.proof.get_unchecked(slice.proof) };
    }
}

impl<'a, R: buffer::raw::Source> Input<&'a mut R> {
    pub fn try_prefix<const MAX: u32>(
        self,
        start: usize,
        count: NonZero<usize>,
    ) -> Result<Input<&'a mut R, Prefix<MAX>>, Error> {
        if count.get() > MAX as usize {
            return Err(Error::Maximum {
                count,
                maximum: MAX,
            });
        }
        range::Error::check(&(start..count.get()), self.source.as_ref().len())
            .map_err(Error::Range)?;
        // SAFETY: the checks admit this source range and bound the positive count by MAX.
        Ok(unsafe { self.prefix(start, NonZero::new_unchecked(count.get() as u32)) })
    }
}

impl<R: buffer::raw::Source, const MAX: u32> Input<&mut R, Prefix<MAX>> {
    pub fn left(&self) -> usize {
        self.source.as_ref().len() - self.proof.end.get() as usize
    }

    pub fn view(&self) -> buffer::View<'_, R> {
        let bounds = ops::Range {
            start: self.proof.start as usize,
            end: self.proof.end.get() as usize,
        };
        // SAFETY: the input retains the original stable source and its admitted range.
        unsafe { buffer::raw::Source::view(&*self.source, bounds) }
    }
}

impl<'a, R: buffer::raw::Consume, const MAX: u32> Input<&'a mut R, Prefix<MAX>> {
    pub fn commit(self) -> &'a mut R {
        let Self { source, proof } = self;
        R::consume(Input {
            source: &mut *source,
            proof,
        });
        source
    }
}

const _: () = {
    assert!(size_of::<Input<&'static mut storage::Shared>>() == size_of::<usize>());
    assert!(
        size_of::<Input<&'static mut storage::Shared, ops::RangeTo<usize>>>()
            == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<Option<Input<&'static mut storage::Shared, ops::RangeTo<usize>>>>()
            == 2 * size_of::<usize>()
    );
    assert!(size_of::<Prefix<{ u32::MAX }>>() == 8);
    assert!(size_of::<Option<Prefix<{ u32::MAX }>>>() == 8);
};

impl<'a, 'd> Input<&'a mut storage::Shared<resident::State<'d>>> {
    pub fn project(
        self,
        index: usize,
        range: ops::Range<usize>,
    ) -> Option<Input<&'a mut storage::Shared<resident::State<'d>>, ops::Range<usize>>> {
        if index != 0 {
            return None;
        }
        let len = NonZero::new(self.source.len())?;
        range::Error::check(&range, len.get()).ok()?;
        Some(Input {
            source: self.source,
            proof: range,
        })
    }
}

impl AsRef<[u8]> for Input<&mut storage::Shared<resident::State<'_>>, ops::Range<usize>> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the exclusive source loan preserves the admitted range until consumption.
        unsafe { self.source.as_ref().get_unchecked(self.proof.clone()) }
    }
}

impl<'a, S: buffer::raw::Store> Input<&'a mut S> {
    pub fn try_tail(
        self,
        start: usize,
    ) -> Result<Input<&'a mut S, (usize, usize)>, consume::Error> {
        let len = self.source.as_ref().len();
        consume::Error::check(start, len)?;
        Ok(Input {
            source: self.source,
            proof: (start, len - start),
        })
    }
}

impl buffer::Residency for Input<&mut storage::Shared, (usize, usize)> {
    fn resident(&self) -> usize {
        buffer::Residency::resident(&*self.source)
    }
}

impl<S, P> Input<S, P> {
    /// # Safety
    /// The source retains the original owner and unchanged bytes for this proof.
    /// Every bound and count in the proof must remain valid for this exact source.
    pub unsafe fn from_parts(source: S, proof: P) -> Self {
        Self { source, proof }
    }

    pub fn as_parts(&self) -> (&S, &P) {
        (&self.source, &self.proof)
    }

    pub fn into_parts(self) -> (S, P) {
        (self.source, self.proof)
    }
}

impl<'a, S: buffer::raw::Source> Input<&'a mut S> {
    /// # Safety
    /// This unchanged source has `start <= count <= len` and `count <= MAX`.
    /// The original source loan used to prove these bounds must have ended.
    pub unsafe fn prefix<const MAX: u32>(
        self,
        start: usize,
        count: NonZero<u32>,
    ) -> Input<&'a mut S, Prefix<MAX>> {
        Input {
            source: self.source,
            proof: Prefix {
                start: start as u32,
                end: count,
            },
        }
    }
}

impl Input<&mut storage::Shared, (usize, usize)> {
    pub fn try_prefix(
        self,
        limit: usize,
    ) -> Result<Option<storage::NonEmpty<storage::Shared>>, rc::Error> {
        let (start, len) = self.proof;
        let Some(amount) = NonZero::new(limit.min(len)) else {
            return Ok(None);
        };
        let mut owner = if amount.get() == len {
            mem::take(self.source)
        } else {
            self.source.try_clone()?
        };
        buffer::raw::Store::restrict(Input {
            source: &mut owner,
            proof: start..start + amount.get(),
        });
        Ok(Some(storage::NonEmpty::projected(Input {
            source: owner,
            proof: amount,
        })))
    }
}

pub(super) fn suffix<S: buffer::raw::Store, const MAX: u32>(
    prefix: Input<&mut S, Prefix<MAX>>,
) -> Input<&mut S, ops::Range<usize>> {
    Input {
        proof: prefix.proof.count().get() as usize..prefix.source.as_ref().len(),
        source: prefix.source,
    }
}

impl<'a, S: buffer::raw::Store> Input<&'a mut S, ops::Range<usize>> {
    pub fn try_select(source: &'a mut S, bounds: ops::Range<usize>) -> Result<Self, range::Error> {
        range::Error::check(&bounds, source.as_ref().len())?;
        Ok(Self {
            source,
            proof: bounds,
        })
    }
}

const _: () = {
    assert!(size_of::<Input<&'static mut Vec<u8>, ops::Range<usize>>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Option<Input<&'static mut Vec<u8>, ops::Range<usize>>>>()
            == size_of::<Input<&'static mut Vec<u8>, ops::Range<usize>>>()
    );
};

// SAFETY: admission retains this exact initialized slice exclusively.
unsafe impl buffer::raw::Consume for &mut [u8] {
    fn consume<const MAX: u32>(prefix: Input<&mut Self, Prefix<MAX>>) {
        buffer::raw::Store::restrict(suffix(prefix));
    }
}

trait Visible: AsRef<[u8]> {}
impl<B: buffer::raw::Source, K> Visible for storage::Tagged<B, K> {}
impl<T: buffer::raw::Consume> Visible for T {}
impl Visible for resident::Exact<'_> {}
impl<const CAP: usize, L: buffer::raw::Length> Visible for Bytes<CAP, L> {}
impl<const N: usize> Visible for Snapshot<N> {}
impl<const N: usize> Visible for &mut Cursor<'_, '_, N> {}

unsafe impl<T: Visible> buffer::raw::Source for T {}

// SAFETY: this immutable borrow preserves the owner's visible range and contents.
unsafe impl buffer::raw::Source for &storage::Shared {}

// SAFETY: shared access through this exclusive loan preserves the owner's range and contents.
unsafe impl buffer::raw::Source for &mut storage::Shared<resident::State<'_>> {}

// SAFETY: shared access preserves the slice's exact range and contents.
unsafe impl buffer::raw::Source for [u8] {}

// SAFETY: shared access preserves the array's complete range and contents.
unsafe impl<const N: usize> buffer::raw::Source for [u8; N] {}

// SAFETY: the immutable borrow preserves the exact slice and its contents.
unsafe impl buffer::raw::Source for &[u8] {}

// SAFETY: the immutable borrow preserves the exact array and its contents.
unsafe impl<const N: usize> buffer::raw::Source for &[u8; N] {}

// SAFETY: shared access cannot mutate Vec; its Sink implementation only appends.
unsafe impl buffer::raw::Source for Vec<u8> {}

// SAFETY: Vec's byte projection returns its existing initialized range unchanged.
unsafe impl buffer::raw::Mutable for Vec<u8> {}

// SAFETY: reborrowing this exclusive slice preserves its descriptor and contents.
unsafe impl buffer::raw::Mutable for &mut [u8] {}

// SAFETY: the exclusive slice retains its initialized range and original borrow.
unsafe impl buffer::raw::Store for &mut [u8] {
    fn empty() -> Option<Self> {
        Some(&mut [])
    }

    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        let (target, range) = slice.into_parts();
        let bytes = mem::take(target);
        // SAFETY: this admitted range belongs to the unchanged exclusive slice.
        *target = unsafe { bytes.get_unchecked_mut(range) };
    }
}

// SAFETY: shared Vec access preserves its bytes; projection keeps its allocation.
unsafe impl buffer::raw::Store for Vec<u8> {
    fn restrict(slice: Input<&mut Self, ops::Range<usize>>) {
        let (target, range) = slice.into_parts();
        let len = range.end - range.start;
        if range.start != 0 {
            let pointer = target.as_mut_ptr();
            // SAFETY: the retained selection proves this initialized range;
            // copying to its prefix stays in the same allocation and may overlap.
            unsafe { sealed::compact(pointer, range.start, len) };
        }
        target.truncate(len);
    }
}

impl<'a> From<storage::NonEmpty<&'a [u8]>> for Input<&'a [u8], NonZero<usize>> {
    fn from(value: storage::NonEmpty<&'a [u8]>) -> Self {
        Self {
            proof: value.len(),
            source: value.into_storage(),
        }
    }
}

impl<S: buffer::raw::Transfer> Input<S, NonZero<usize>> {
    pub(in crate::buffer) fn try_bytes(self) -> Result<storage::raw::Init, storage::AllocError> {
        let proof = NonZero::<u32>::try_from(self.proof).map_err(|_width| {
            storage::AllocError::Capacity(consume::Error::new(self.proof, u32::MAX as usize))
        })?;
        Ok(storage::raw::Init::try_copy(
            Input {
                source: self.source,
                proof,
            },
            (),
        )?)
    }
}

impl<'a, 'd, P> From<provided::raw::Field<'a, 'd, P>> for Input<&'a mut &'d mut [u8], P> {
    fn from(field: provided::raw::Field<'a, 'd, P>) -> Self {
        let (source, proof) = field.into_parts();
        Self { source, proof }
    }
}

impl<'a, 'r, S: buffer::raw::Source, N: buffer::raw::Length>
    Input<&'a hold::raw::Set<'r, S, N>, NonZero<usize>>
{
    pub(in crate::buffer) fn ranges(source: &'a hold::raw::Set<'r, S, N>) -> Option<Self> {
        Some(Self {
            source,
            proof: NonZero::new(source.len())?,
        })
    }
}
