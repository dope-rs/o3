use std::{iter::FusedIterator, num::NonZero, ops::ControlFlow};

use resident::Admission as _;

use crate::{
    base::marker::ThreadBound,
    buffer::{
        self, Residency,
        hold::{
            self, Owner, limits,
            ranges::{Error, retain},
        },
        resident,
        segments::{self, ranges},
        storage::{self, Owned, Shared, provided},
    },
    mem::{Rejected, slot},
};

/// # Safety
/// Preserve selected bytes for 'd: copy residency <= length, retained <= max(length, source residency).
/// Admit budget and limits before writing place once; failure or decline preserves source and writes nothing.
pub unsafe trait Retain<'d>: AsRef<[u8]> + Residency {
    type Payer;

    /// # Safety
    /// `source` exposes this view's unchanged backing and complete selected range.
    /// Its borrow may be shortened, never extended.
    unsafe fn project<'a, S: ?Sized>(
        view: buffer::View<'a, S>,
        source: &'a Self,
    ) -> buffer::View<'a, Self> {
        buffer::View {
            source,
            proof: view.proof,
        }
    }

    fn try_copy<'p, T: From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        storage::Owned::try_slice(budget.any(), view.as_slice(), out).map_err(hold::Error::Resident)
    }

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        Self::try_copy(view, budget, out)
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        _: buffer::View<'_, Self>,
        _: resident::Budget<'d, Self::Payer>,
        _: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Probe<'p, T, B> {
        Ok(ControlFlow::Break(out))
    }
}

type Probe<'p, T, B> = Result<
    ControlFlow<slot::Vacant<'p, T, B>, slot::Occupied<'p, T, B>>,
    Rejected<slot::Vacant<'p, T, B>, hold::Error>,
>;

// SAFETY: slices copy their selected immutable bytes and issue no retained source edge.
// The original copy initializer writes place once only after allocation succeeds.
unsafe impl<'d> Retain<'d> for [u8] {
    type Payer = resident::Any;
}
unsafe impl<'d> Retain<'d> for &[u8] {
    type Payer = resident::Any;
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
            Ok(ControlFlow::Continue(owner)) => Ok(ControlFlow::Continue(
                out.insert(T::from(Shared::<Owner<'d>>::from(owner))),
            )),
            Ok(ControlFlow::Break(())) => Ok(ControlFlow::Break(out)),
            Err(cause) => Err(Rejected::new(out, hold::Error::Account(cause))),
        }
    }
}

fn try_clone<'d, O>(
    view: buffer::View<'_, storage::Shared<Option<O>>>,
) -> Result<Shared<Owner<'d>>, hold::Error>
where
    Option<O>: buffer::raw::Retain + Residency + resident::Backing<'d>,
{
    if view.is_empty() {
        return Ok(Shared::<Owner<'d>>::EMPTY);
    }
    Ok(view
        .try_clone()
        .map_err(resident::AllocError::Retain)?
        .into())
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

/// One source and compact range sequence validated as a complete logical body.
#[repr(C)]
#[derive(Debug)]
pub struct Set<'ranges, S, N = u32> {
    source: S,
    ranges: &'ranges [(N, N)],
    len: usize,
    thread: ThreadBound,
}

impl<'ranges, S: buffer::raw::Source, N: buffer::raw::Length> Set<'ranges, S, N> {
    /// # Safety
    /// Keep these admitted nonempty ranges within this source's unchanged coordinate origin.
    /// Count is <=u32::MAX and their exact sum is len; copied sources preserve all bytes.
    pub unsafe fn from_parts(source: S, ranges: &'ranges [(N, N)], len: usize) -> Self {
        const { assert!(N::MAX <= u32::MAX as usize) };
        Self {
            source,
            ranges,
            len,
            thread: ThreadBound::NEW,
        }
    }

    fn view(&self, start: N, end: N) -> buffer::View<'_, S> {
        // SAFETY: callers select validated entries from this same Set.
        unsafe { buffer::raw::Source::view(&self.source, start.into_usize()..end.into_usize()) }
    }
    /// Validates each range and its complete logical length against this source.
    /// At most `u32::MAX` ranges each contribute at most `u32::MAX` bytes,
    /// so their sum fits `usize` on the supported 64-bit or wider targets.
    pub fn try_new(
        source: S,
        ranges: &'ranges [(N, N)],
        expected: usize,
    ) -> Result<Self, Rejected<S, Error<N>>> {
        const { assert!(N::MAX <= u32::MAX as usize) };
        if ranges.len() > u32::MAX as usize {
            return Err(Rejected::new(
                source,
                Error::Count {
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
                return Err(Rejected::new(source, Error::Order { index, start, end }));
            }
            if last > len {
                return Err(Rejected::new(
                    source,
                    Error::Bounds {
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
            return Err(Rejected::new(source, Error::Length { expected, actual }));
        }
        // SAFETY: every range, the count, and their exact sum were admitted above.
        Ok(unsafe { Self::from_parts(source, ranges, actual) })
    }

    pub fn into_parts(self) -> (S, &'ranges [(N, N)], usize) {
        (self.source, self.ranges, self.len)
    }

    pub fn get(&self, index: usize) -> Option<buffer::View<'_, S>> {
        let &(start, end) = self.ranges.get(index)?;
        Some(self.view(start, end))
    }

    pub fn iter(&self) -> Iter<'_, 'ranges, S, N> {
        Iter {
            plan: self,
            remaining: self.count(),
        }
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
            &[(start, end)] => Some(self.view(start, end).as_slice()),
            _ => None,
        }
    }
}

impl<N: buffer::raw::Length> Set<'_, &storage::Shared, N> {
    /// Retains every validated range while preserving this plan for retry.
    pub fn try_retain<'d>(&self) -> Result<Option<segments::raw::Data<'d>>, retain::Error> {
        Set {
            source: buffer::View::new(self.source),
            ranges: self.ranges,
            len: self.len,
            thread: self.thread,
        }
        .try_retain()
    }
}

impl<N: buffer::raw::Length> Set<'_, buffer::View<'_, storage::Shared>, N> {
    /// Retains every validated range while preserving this plan for retry.
    pub fn try_retain<'d>(&self) -> Result<Option<segments::raw::Data<'d>>, retain::Error> {
        let Some(count) = NonZero::new(self.count().into_raw()) else {
            return Ok(None);
        };
        if let &[(start, end)] = self.ranges {
            let mut view = self.source;
            view.proof = self.view(start, end).as_slice();
            let owner: storage::Shared<resident::State<'d>> =
                view.try_clone().map_err(retain::Error::Retain)?.into();
            // SAFETY: retaining the selected range preserves its nonempty extent.
            return Ok(Some(unsafe { storage::raw::present(owner) }.into()));
        }
        let block = ranges::raw::Header::allocate(count).map_err(retain::Error::Metadata)?;
        let owner = self
            .source
            .try_clone()
            .map_err(retain::Error::Retain)?
            .into();
        // SAFETY: the retained owner has the same origin used to admit all ranges.
        Ok(Some(
            unsafe { ranges::raw::Owned::initialize(block, owner, self.ranges, count, self.len) }
                .into(),
        ))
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
        let mut source = self.source;
        if let &[(start, end)] = self.ranges {
            buffer::raw::Store::project(unsafe {
                buffer::raw::Input::from_parts(&mut source, start.into_usize()..end.into_usize())
            });
            // SAFETY: the admitted range is nonempty.
            return Ok(Some(unsafe { storage::raw::present(source) }.into()));
        }
        // SAFETY: the source retains at least two admitted ranges and their exact sum.
        let owner = unsafe { ranges::raw::Owned::try_new(source, self.ranges, count, self.len) }?;
        Ok(Some(owner.into()))
    }
}

const _: () = {
    assert!(size_of::<Set<'static, &'static [u8]>>() == 5 * size_of::<usize>());
    assert!(size_of::<Set<'static, &'static storage::Shared>>() == 4 * size_of::<usize>());
};

/// Views over one completely validated compact range sequence.
pub struct Iter<'plan, 'ranges, S, N = u32> {
    plan: &'plan Set<'ranges, S, N>,
    remaining: segments::Count,
}

impl<'plan, S: buffer::raw::Source, N: buffer::raw::Length> Iterator for Iter<'plan, '_, S, N> {
    type Item = buffer::View<'plan, S>;

    fn next(&mut self) -> Option<Self::Item> {
        let left = NonZero::new(self.remaining.into_raw())?.get();
        let plan = self.plan;
        let total = plan.count().into_raw();
        let index = (total - left) as usize;
        // SAFETY: `Set::iter` binds this private cursor to `plan` and its exact
        // validated count. Every yielded item decrements it once, so nonzero
        // `left` proves both the range index and the successor count.
        let (start, end) = unsafe { *plan.ranges.as_ptr().add(index) };
        self.remaining = segments::Count::new(left - 1);
        Some(plan.view(start, end))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.remaining.into_raw() as usize;
        (left, Some(left))
    }
}

impl<S: buffer::raw::Source, N: buffer::raw::Length> ExactSizeIterator for Iter<'_, '_, S, N> {}
impl<S: buffer::raw::Source, N: buffer::raw::Length> FusedIterator for Iter<'_, '_, S, N> {}

const _: () = assert!(size_of::<Iter<'static, 'static, &'static [u8]>>() == 2 * size_of::<usize>());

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
        let Some(len) = NonZero::new(self.len()) else {
            return Ok(None);
        };
        // SAFETY: admission retained all ranges and their exact byte sum.
        let init = unsafe { storage::raw::Init::try_bytes(len, self) }?;
        Ok(Some(storage::NonEmpty::from(init)))
    }
}

impl<'frame, N: buffer::raw::Length> Set<'_, &'frame [u8], N> {
    pub fn try_slice<T: From<storage::Shared>>(
        self,
    ) -> Result<ControlFlow<T, &'frame [u8]>, storage::AllocError> {
        let Some(len) = NonZero::new(self.len()) else {
            return Ok(ControlFlow::Continue(&[]));
        };
        if let &[(start, end)] = self.ranges {
            // SAFETY: the original source retains this admitted range for 'frame.
            let bytes = unsafe { self.source.get_unchecked(start.into_usize()..end.into_usize()) };
            return Ok(ControlFlow::Continue(bytes));
        }
        // SAFETY: these same admitted ranges retain exactly len bytes.
        let init = unsafe { storage::raw::Init::try_bytes(len, &self) }?;
        let owner = storage::NonEmpty::from(init);
        Ok(ControlFlow::Break(T::from(owner.into_storage())))
    }
}
