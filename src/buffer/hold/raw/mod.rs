use std::{collections, iter::FusedIterator, marker::PhantomData, num::NonZero, ops::ControlFlow};

use crate::{
    base::{Either, marker::ThreadBound},
    buffer::{
        self, Residency,
        bytes::bounded::{MAX, Value},
        hold::{
            self, Owner, limits,
            ranges::{self, retain::Error},
        },
        resident, segments,
        storage::{self, Owned, Shared, provided},
        write::consume::scope,
    },
    mem::{Rejected, slot},
};

pub use duplex::Duplex;
pub use guarded::Guarded;
pub use ordered::Ordered;
use resident::Admission as _;
pub use retain::Retain;
use retain::try_clone;
pub use selected::Selected;
pub use stage::Stage;
pub use staged::Staged;

mod duplex;
mod guarded;
mod ordered;
mod retain;
mod sealed;
mod selected;
mod stage;
mod staged;

/// # Safety
/// Selection borrows this exact head. After a full commit every successor fits MAX.
pub unsafe trait Cursor: buffer::raw::Consume + Sized {
    fn select(&mut self) -> Result<Option<Selected<'_, Self>>, scope::Error> {
        let len = self.as_ref().len();
        if len > MAX {
            return Err(scope::Error::Maximum {
                count: unsafe { NonZero::new_unchecked(len) },
                maximum: MAX as u32,
            });
        }
        Ok(Selected::new(self, len as u32))
    }
}

pub struct Empty<'d, P>(PhantomData<(*mut &'d (), P)>);

impl<P> Empty<'_, P> {
    pub const NEW: Self = Self(PhantomData);
}

type Projection<'a, A, B> = Either<buffer::View<'a, A>, buffer::View<'a, B>>;

/// # Safety
/// Child keeps the same initialized origin, span and stable bytes. Return None only for vacancy.
pub(in crate::buffer) unsafe trait Head: AsRef<[u8]> {
    type First: AsRef<[u8]>;
    type Second: AsRef<[u8]>;

    fn head(&self) -> Option<Either<&Self::First, &Self::Second>>;

    fn project<'a>(
        view: buffer::View<'a, Self>,
    ) -> Option<Projection<'a, Self::First, Self::Second>>
    where
        Self::First: 'a,
        Self::Second: 'a,
    {
        let proof = view.proof;
        Some(match view.source.head()? {
            Either::Left(source) => Either::Left(buffer::View { source, proof }),
            Either::Right(source) => Either::Right(buffer::View { source, proof }),
        })
    }
}

fn bytes<'a, L: AsRef<[u8]>, R: AsRef<[u8]>>(head: Either<&'a L, &'a R>) -> &'a [u8] {
    match head {
        Either::Left(first) => first.as_ref(),
        Either::Right(second) => second.as_ref(),
    }
}

type Probe<'p, T, B> = Result<
    ControlFlow<slot::Vacant<'p, T, B>, slot::Occupied<'p, T, B>>,
    Rejected<slot::Vacant<'p, T, B>, hold::Error>,
>;

#[derive(Debug)]
pub enum OrderError {
    Range { start: usize, end: usize },
    Reserve(collections::TryReserveError),
}

/// One source and compact range sequence validated as a complete logical body.
#[repr(C)]
#[derive(Debug)]
pub struct Set<'ranges, S, N = u32> {
    source: S,
    ranges: &'ranges [(N, N)],
    len: usize,
    thread: ThreadBound,
}

const _: () = {
    assert!(size_of::<Set<'static, &'static [u8]>>() == 5 * size_of::<usize>());
    assert!(size_of::<Set<'static, &'static storage::Shared>>() == 4 * size_of::<usize>());
};

/// Views over one completely validated compact range sequence.
pub struct Iter<'plan, 'ranges, S, N = u32> {
    plan: &'plan Set<'ranges, S, N>,
    next: usize,
}

impl<S: buffer::raw::Source, N: buffer::raw::Length> ExactSizeIterator for Iter<'_, '_, S, N> {}
impl<S: buffer::raw::Source, N: buffer::raw::Length> FusedIterator for Iter<'_, '_, S, N> {}

const _: () = assert!(size_of::<Iter<'static, 'static, &'static [u8]>>() == 2 * size_of::<usize>());

pub trait Slice: AsRef<[u8]> + Residency {
    fn try_admit(_: buffer::View<'_, Self>) -> Result<(), hold::Error> {
        Ok(())
    }
}
impl Slice for [u8] {}
impl Slice for &[u8] {}

// SAFETY: slices copy their selected immutable bytes and issue no retained source edge.
// The original copy initializer writes place once only after allocation succeeds.
unsafe impl<'d, S: Slice + ?Sized> Retain<'d> for S {
    type Payer = resident::Any;

    fn try_copy<'p, T: From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        S::try_admit(view)?;
        Owned::try_slice(budget, view.as_slice(), out).map_err(hold::Error::Resident)
    }
}

// SAFETY: the selected range borrows this exact provided owner and registration.
// Accounting writes this same place once after all fallible admission; decline/error writes none.
unsafe impl<'d, A: provided::raw::Bill, L: provided::raw::Layout> Retain<'d>
    for storage::Shared<provided::raw::Owner<'d, A, L>>
where
    resident::Kind<'d>: From<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>,
{
    type Payer = A::Payer;

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, A::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        let ControlFlow::Continue(owner) = provided::raw::Slice::from_view(view)
            .try_register(budget, ())
            .map_err(hold::Error::Account)?;
        Ok(out.insert(T::from(Shared::<Owner<'d>>::from(owner))))
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, A::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Probe<'p, T, B> {
        match provided::raw::Slice::from_view(view).try_register(budget, limit) {
            Ok(ControlFlow::Continue(owner)) => {
                Ok(ControlFlow::Continue(out.insert(T::from(Shared::<
                    Owner<'d>,
                >::from(
                    owner
                )))))
            }
            Ok(ControlFlow::Break(())) => Ok(ControlFlow::Break(out)),
            Err(cause) => Err(Rejected::new(out, hold::Error::Account(cause))),
        }
    }
}

// SAFETY: cloning the selected immutable range retains its original allocation edge.
// The shared initializer writes the borrowed place once only after successful retention.
unsafe impl<'d, O> Retain<'d> for storage::Shared<Option<O>>
where
    Option<O>: buffer::raw::Retain + Residency + resident::Backing<'d> + resident::Apart,
{
    type Payer = resident::Any;

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        _: resident::Budget<'d>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        Ok(out.insert(T::from(try_clone(view)?)))
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Probe<'p, T, B> {
        let extra = view.len().max(view.resident());
        if limit.check(budget, extra).is_break() {
            return Ok(ControlFlow::Break(out));
        }
        match try_clone(view) {
            Ok(owner) => Ok(ControlFlow::Continue(out.insert(T::from(owner)))),
            Err(error) => Err(Rejected::new(out, error)),
        }
    }
}

trait Retention {
    const COPY: bool;
}

impl Retention for &[u8] {
    const COPY: bool = true;
}

impl<O> Retention for Shared<O> {
    const COPY: bool = false;
}

unsafe impl<'d, S: Retention + Retain<'d>> Retain<'d> for Value<S> {
    type Payer = S::Payer;

    fn try_copy<'p, T: From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        let source = buffer::raw::Slices::from_source(&view);
        Ok(Owned::try_copy(source, budget.any(), out)?)
    }

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        if S::COPY {
            Self::try_copy(view, budget, out)
        } else {
            S::try_retain(view.into_inner(), budget, out)
        }
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Probe<'p, T, B> {
        Retain::try_share(view.into_inner(), budget, limit, out)
    }
}

struct Pick<S, N>(S, (N, N));

pub(in crate::buffer) struct Only<'d>(Shared<resident::State<'d>>);

impl<'d> Only<'d> {
    pub(in crate::buffer) fn into_inner(self) -> Shared<resident::State<'d>> {
        self.0
    }
}

impl<'ranges, S: buffer::raw::Source, N: buffer::raw::Length> Set<'ranges, S, N> {
    /// # Safety
    /// Keep these admitted nonempty ranges within this source's unchanged coordinate origin.
    /// Count is <=u32::MAX and their exact sum is len; copied sources preserve all bytes.
    pub unsafe fn from_parts(source: S, ranges: &'ranges [(N, N)], len: usize) -> Self {
        Self::admitted(source, ranges, len)
    }

    fn admitted(source: S, ranges: &'ranges [(N, N)], len: usize) -> Self {
        const { assert!(N::MAX.get() <= u32::MAX as usize) };
        Self {
            source,
            ranges,
            len,
            thread: ThreadBound::NEW,
        }
    }

    /// Validates each range and its complete logical length against this source.
    /// At most `u32::MAX` ranges each contribute at most `u32::MAX` bytes,
    /// so their sum fits `usize` on the supported 64-bit or wider targets.
    pub fn try_new(
        source: S,
        ranges: &'ranges [(N, N)],
        expected: usize,
    ) -> Result<Self, Rejected<S, ranges::Error<N>>> {
        if ranges.len() > u32::MAX as usize {
            return Err(Rejected::new(
                source,
                ranges::Error::Count {
                    actual: ranges.len(),
                },
            ));
        }
        let len = source.as_ref().len();
        let mut actual = 0usize;
        for (index, &(start, end)) in ranges.iter().enumerate() {
            let index = index as u32;
            let first = start.into_usize();
            let last = end.into_usize();
            if first >= last {
                return Err(Rejected::new(
                    source,
                    ranges::Error::Order { index, start, end },
                ));
            }
            if last > len {
                return Err(Rejected::new(
                    source,
                    ranges::Error::Bounds {
                        index,
                        start,
                        end,
                        len,
                    },
                ));
            }
            actual = actual.wrapping_add(last - first);
        }
        if actual != expected {
            return Err(Rejected::new(
                source,
                ranges::Error::Length { expected, actual },
            ));
        }
        Ok(Self::admitted(source, ranges, actual))
    }

    pub fn into_parts(self) -> (S, &'ranges [(N, N)], usize) {
        (self.source, self.ranges, self.len)
    }

    pub fn get(&self, index: usize) -> Option<buffer::View<'_, S>> {
        let &pair = self.ranges.get(index)?;
        Some(sealed::view(Pick(&self.source, pair)))
    }

    pub fn iter(&self) -> Iter<'_, 'ranges, S, N> {
        Iter {
            plan: self,
            next: 0,
        }
    }

    pub fn chunks(&self) -> impl ExactSizeIterator<Item = storage::NonEmpty<&[u8]>> {
        self.iter()
            .map(|view| unsafe { buffer::raw::Source::nonempty(view.as_slice()) })
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns the range count admitted by construction.
    pub const fn count(&self) -> segments::Count {
        segments::Count::new(self.ranges.len() as u32)
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match self.ranges {
            [] => Some(&[]),
            &[pair] => Some(sealed::view(Pick(&self.source, pair)).as_slice()),
            _ => None,
        }
    }
}

impl<N: buffer::raw::Length> Set<'_, buffer::View<'_, storage::Shared>, N> {
    /// Retains every validated range while preserving this plan for retry.
    pub fn try_retain<'d>(&self) -> Result<Option<segments::raw::Data<'d>>, Error> {
        let Some(count) = NonZero::new(self.count().into_raw()) else {
            return Ok(None);
        };
        if let &[pair] = self.ranges {
            let mut view = self.source;
            view.proof = sealed::view(Pick(&self.source, pair)).as_slice();
            let owner: storage::Shared<resident::State<'d>> =
                view.try_clone().map_err(Error::Retain)?.into();
            return Ok(Some(storage::NonEmpty::from(Only(owner)).into()));
        }
        Ok(Some(sealed::try_borrow(self, count)?.into()))
    }
}

impl<'d, N: buffer::raw::Length> Set<'_, storage::Shared<resident::State<'d>>, N> {
    pub fn try_retain(
        self,
    ) -> Result<
        Option<segments::raw::Data<'d>>,
        Rejected<storage::Shared<resident::State<'d>>, crate::alloc::Error>,
    > {
        let Some(count) = NonZero::new(self.count().into_raw()) else {
            return Ok(None);
        };
        if let &[pair] = self.ranges {
            let mut source = self.source;
            sealed::project(Pick(&mut source, pair));
            return Ok(Some(storage::NonEmpty::from(Only(source)).into()));
        }
        Ok(Some(sealed::try_own(self, count)?.into()))
    }
}

impl<'plan, S: buffer::raw::Source, N: buffer::raw::Length> Iterator for Iter<'plan, '_, S, N> {
    type Item = buffer::View<'plan, S>;

    fn next(&mut self) -> Option<Self::Item> {
        let view = self.plan.get(self.next)?;
        self.next += 1;
        Some(view)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.plan.ranges.len() - self.next;
        (left, Some(left))
    }
}

impl<S: buffer::raw::Source, N: buffer::raw::Length> buffer::raw::Transfer for Set<'_, S, N> {
    unsafe fn copy_to(&self, target: *mut u8) {
        // SAFETY: Set retains every admitted range; the destination covers their exact sum.
        unsafe {
            buffer::raw::IteratorExt::copy_to(self.iter().map(|view| view.as_slice()), target)
        };
    }
}

impl<S: buffer::raw::Source, N: buffer::raw::Length> Set<'_, S, N> {
    pub fn try_copy(
        &self,
    ) -> Result<Option<storage::NonEmpty<storage::Shared>>, storage::AllocError> {
        let Some(input) = buffer::raw::Input::ranges(self) else {
            return Ok(None);
        };
        let init = input.try_bytes()?;
        Ok(Some(storage::NonEmpty::from(init)))
    }
}

impl<'frame, N: buffer::raw::Length> Set<'_, &'frame [u8], N> {
    pub fn try_slice<T: From<storage::Shared>>(
        self,
    ) -> Result<ControlFlow<T, &'frame [u8]>, storage::AllocError> {
        let Some(input) = buffer::raw::Input::ranges(&self) else {
            return Ok(ControlFlow::Continue(&[]));
        };
        if let &[pair] = self.ranges {
            let bytes = sealed::view(Pick(self.source, pair)).as_slice();
            return Ok(ControlFlow::Continue(bytes));
        }
        let init = input.try_bytes()?;
        let owner = storage::NonEmpty::from(init);
        Ok(ControlFlow::Break(T::from(owner.into_storage())))
    }
}
