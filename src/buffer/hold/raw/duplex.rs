use std::ops::ControlFlow;

use crate::{
    base::Either,
    buffer::{
        self,
        hold::{self, Owner, limits},
        resident::{self, staging::Buf},
        storage::{Owned, Shared},
        write::consume::scope::Prefix,
    },
    mem::slot,
};

pub struct Duplex<'d, B: hold::raw::Stage<'d>, C, T> {
    pub stage: B,
    pub choice: hold::raw::Choice<'d, B::Staged, C, T>,
}

impl<'d, B: hold::raw::Stage<'d>, C, T> Duplex<'d, B, C, T> {
    pub fn new(stage: B) -> Self {
        Self {
            stage,
            choice: hold::raw::Choice::Vacant(&[]),
        }
    }
}

unsafe impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Source, T> hold::raw::Head
    for Duplex<'d, B, C, T>
{
    type First = Buf<'d, B::Payer>;
    type Second = C;

    fn head(&self) -> Option<Either<&Self::First, &Self::Second>> {
        match &self.choice {
            hold::raw::Choice::Vacant(_) => None,
            hold::raw::Choice::Staged { proof, .. } => Some(Either::Left(self.stage.staged(proof))),
            hold::raw::Choice::Chunk { chunk, .. } => Some(Either::Right(chunk)),
        }
    }
}

impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Source, T> AsRef<[u8]> for Duplex<'d, B, C, T> {
    fn as_ref(&self) -> &[u8] {
        hold::raw::Head::head(self).map_or(&[], super::bytes)
    }
}

unsafe impl<'d, B, C, T> hold::raw::Retain<'d> for Duplex<'d, B, C, T>
where
    B: hold::raw::Stage<'d>,
    C: buffer::raw::Source + hold::raw::Retain<'d, Payer = B::Payer>,
{
    type Payer = B::Payer;

    fn try_copy<'p, S: From<Owned<resident::Budget<'d>>>, P>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, S, P>,
    ) -> Result<slot::Occupied<'p, S, P>, hold::Error> {
        match hold::raw::Head::project(view) {
            None => Ok(out.insert(S::from(Owned::default()))),
            Some(Either::Left(staged)) => hold::raw::Retain::try_copy(staged, budget, out),
            Some(Either::Right(chunk)) => C::try_copy(chunk, budget, out),
        }
    }

    fn try_retain<'p, S: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, P>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, S, P>,
    ) -> Result<slot::Occupied<'p, S, P>, hold::Error> {
        match hold::raw::Head::project(view) {
            None => Ok(out.insert(S::from(Shared::<Owner<'_>>::EMPTY))),
            Some(Either::Left(staged)) => hold::raw::Retain::try_retain(staged, budget, out),
            Some(Either::Right(chunk)) => C::try_retain(chunk, budget, out),
        }
    }

    fn try_share<'p, S: From<Shared<Owner<'d>>>, P>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, S, P>,
    ) -> hold::raw::Probe<'p, S, P> {
        match hold::raw::Head::project(view) {
            None => Ok(ControlFlow::Break(out)),
            Some(Either::Left(staged)) => hold::raw::Retain::try_share(staged, budget, limit, out),
            Some(Either::Right(chunk)) => C::try_share(chunk, budget, limit, out),
        }
    }
}

unsafe impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Consume, T> buffer::raw::Consume
    for Duplex<'d, B, C, T>
{
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, Prefix<MAX>>) {
        let (source, end) = prefix.into_parts();
        match &mut source.choice {
            hold::raw::Choice::Vacant(_) => {}
            hold::raw::Choice::Staged { proof, target, .. } => {
                let stage = source.stage.staged_mut(proof);
                buffer::raw::Consume::consume(unsafe {
                    buffer::raw::Input::from_parts(stage, end)
                });
                *target = None;
            }
            hold::raw::Choice::Chunk { chunk, .. } => {
                C::consume(unsafe { buffer::raw::Input::from_parts(chunk, end) });
            }
        }
    }
}
