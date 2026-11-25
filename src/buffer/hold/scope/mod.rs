use std::{mem, num, ops};

use scope::{Brand, End};
use storage::range;

use crate::{
    buffer,
    buffer::{Read as _, hold, resident, storage, write::consume, write::consume::scope},
};

/// A source scope paired with its exact resident-accounting authority.
pub struct Input<'input, 'd, R: buffer::Source, B = ()> {
    source: scope::Input<'input, R, B>,
    budget: &'input resident::Budget<'d>,
}

impl<'input, 'd, R: buffer::Source, B> Input<'input, 'd, R, B> {
    /// Borrows this scope's original source and accounting authority.
    pub const fn as_parts(&self) -> (&'input R, &'input resident::Budget<'d>) {
        (self.source.source(), self.budget)
    }
}

impl<'input, 'd, R: buffer::Source> Input<'input, 'd, R> {
    pub fn consume<T, const MAX: u32>(
        source: &mut R,
        budget: &resident::Budget<'d>,
        run: impl for<'id, 'a> FnOnce(Input<'a, 'd, R, Brand<'id>>) -> (Option<End<'id, MAX>>, T),
    ) -> T
    where
        R: buffer::Cursor + buffer::raw::Consume,
    {
        scope::Input::consume(source, |source| run(Input { source, budget }))
    }

    pub const fn new(source: &'input R, budget: &'input resident::Budget<'d>) -> Self {
        Self {
            source: scope::Input::new(source),
            budget,
        }
    }

    pub fn scope<T>(self, run: impl for<'id> FnOnce(Input<'input, 'd, R, Brand<'id>>) -> T) -> T {
        let Self { source, budget } = self;
        source.scope(|source| run(Input { source, budget }))
    }
}

impl<'id, 'input, 'd, R: buffer::Cursor> Input<'input, 'd, R, Brand<'id>> {
    pub fn try_prefix<const MAX: u32>(
        &self,
        start: usize,
        count: num::NonZero<usize>,
    ) -> Result<(Deferred<'input, 'd, R>, End<'id, MAX>), scope::Error> {
        let (plan, end) = self.source.try_prefix(start, count)?;
        Ok((Deferred::new(plan, self.budget), end))
    }
}

impl<'input, 'd, R: buffer::Cursor, B> Input<'input, 'd, R, B> {
    pub fn try_plan(
        &self,
        range: ops::Range<usize>,
    ) -> Result<Deferred<'input, 'd, R>, range::Error> {
        Ok(Deferred::new(
            self.source.source().try_get(range)?,
            self.budget,
        ))
    }

    pub fn as_slice(&self) -> &'input [u8] {
        self.source.as_slice()
    }
}

impl<'input, 'd, R: buffer::Complete, B> Input<'input, 'd, R, B> {
    pub fn defer_all(&self) -> Deferred<'input, 'd, R> {
        Deferred::new(self.source.source().view(), self.budget)
    }
}

#[must_use]
pub struct Deferred<'input, 'd, R: buffer::Source + 'input, P = ()> {
    view: R::View<'input>,
    budget: &'input resident::Budget<'d>,
    choice: P,
}

/// One deferred range with its retention policy and resident ceiling locked.
pub type Bound<'input, 'd, R> = Deferred<'input, 'd, R, hold::Choice>;

impl<'input, 'd, R: buffer::Source + 'input, P> Deferred<'input, 'd, R, P> {
    pub fn as_slice(&self) -> &'input [u8] {
        self.view.as_slice()
    }

    pub const fn budget(&self) -> &'input resident::Budget<'d> {
        self.budget
    }

    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    pub fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }
}

impl<'input, 'd, R: buffer::Source + 'input> Deferred<'input, 'd, R> {
    fn new(view: R::View<'input>, budget: &'input resident::Budget<'d>) -> Self {
        Self {
            view,
            budget,
            choice: (),
        }
    }

    pub fn try_split<const N: usize>(self) -> Result<(&'input [u8; N], Self), consume::Error> {
        let (head, tail) = self.view.try_split()?;
        Ok((head, Self::new(tail, self.budget)))
    }

    pub fn bind(self, policy: hold::Policy) -> Bound<'input, 'd, R>
    where
        R: hold::raw::Retain<'d>,
    {
        let choice = policy.choose(self.len(), || R::resident(&self.view));
        Bound {
            view: self.view,
            budget: self.budget,
            choice,
        }
    }
}

impl<'input, 'd, R: buffer::Source + 'input> Bound<'input, 'd, R> {
    pub fn defer(self) -> Deferred<'input, 'd, R> {
        Deferred::new(self.view, self.budget)
    }
}

impl<'input, 'd, R: hold::raw::Retain<'d> + 'input> Bound<'input, 'd, R> {
    /// Maximum resident bytes produced when this exact bound is retained.
    pub fn ceiling(&self) -> usize {
        match self.choice {
            hold::Choice::Empty => 0,
            hold::Choice::Copy => self.len(),
            hold::Choice::Share => self.len().max(R::resident(&self.view)),
        }
    }

    #[inline(always)]
    pub fn try_retain(&self) -> Result<hold::Retained<'d>, hold::Error> {
        match self.choice {
            hold::Choice::Empty => Ok(resident::Shared::new().into()),
            hold::Choice::Copy => R::try_copy(&self.view, self.budget).map(hold::Retained::from),
            hold::Choice::Share => R::try_retain(&self.view, self.budget),
        }
    }

    /// Attempts optional Share retention without copying payload bytes.
    /// A decline or error preserves this bound for the caller's fallback.
    pub fn try_retain_with(&self, limit: usize) -> Result<Option<hold::Retained<'d>>, hold::Error> {
        if self.choice != hold::Choice::Share {
            return Ok(None);
        }
        R::try_retain_with(&self.view, self.budget, limit)
    }

    /// Retains this range and ends the bound if resident admission fails.
    pub fn try_into(self) -> Result<resident::Shared<'d>, hold::Error> {
        self.try_retain().map(hold::Retained::into_shared)
    }
}

const _: () = {
    let word = mem::size_of::<usize>();
    assert!(mem::size_of::<Deferred<'static, 'static, storage::Shared>>() == 4 * word);
    assert!(mem::size_of::<Input<'static, 'static, storage::Shared, Brand<'static>>>() == 2 * word);
    assert!(size_of::<Bound<'static, 'static, storage::Shared>>() == 5 * word);
    assert!(size_of::<Option<Bound<'static, 'static, storage::Shared>>>() == 5 * word);
    assert!(size_of::<Result<resident::Shared<'static>, hold::Error>>() == 5 * word);
    assert!(size_of::<Result<hold::Retained<'static>, hold::Error>>() == 5 * word);
};
