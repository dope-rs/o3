use std::{marker::PhantomData, mem, num::NonZero, ops::ControlFlow};

use crate::{
    base::Either,
    buffer::{
        self,
        hold::{self, Owner, limits},
        resident::{
            self,
            staging::{Buf, reserve},
        },
        storage::{Owned, Shared},
        write::{
            Sink as _,
            consume::{Consume as _, scope},
        },
    },
    mem::slot,
};

enum Input<'d, P, C> {
    Vacant(PhantomData<&'d ()>),
    Staged {
        proof: P,
        pending: Option<C>,
        target: Option<NonZero<u32>>,
    },
    Chunk {
        chunk: C,
        active: bool,
    },
}

type Error = Either<scope::Error, reserve::Error>;

pub struct Duplex<'d, B: hold::raw::Stage<'d>, C> {
    pub stage: B,
    input: Input<'d, B::Staged, C>,
}

impl<'d, B: hold::raw::Stage<'d>, C: hold::raw::Cursor> Duplex<'d, B, C> {
    pub fn new(stage: B) -> Self {
        Self {
            stage,
            input: Input::Vacant(PhantomData),
        }
    }

    pub fn try_receive(&mut self, chunk: C) -> Result<bool, C> {
        match &mut self.input {
            Input::Vacant(_) => {
                self.input = Input::Chunk {
                    chunk,
                    active: false,
                };
                Ok(false)
            }
            Input::Staged { proof, pending, .. } if pending.is_none() => {
                *pending = Some(chunk);
                Ok(!self.stage.staged(proof).is_empty())
            }
            _ => Err(chunk),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.input, Input::Chunk { active: true, .. })
    }

    pub fn is_empty(&self) -> bool {
        self.as_ref().is_empty()
            && !matches!(&self.input, Input::Staged { pending: Some(chunk), .. } if !chunk.as_ref().is_empty())
    }

    pub fn clear(&mut self) {
        self.input = Input::Vacant(PhantomData);
    }

    pub fn discard(&mut self) {
        match &mut self.input {
            Input::Staged { pending, .. } => *pending = None,
            _ => self.clear(),
        }
    }

    pub fn direct(&mut self) {
        if matches!(&self.input, Input::Chunk { chunk, .. } if chunk.as_ref().is_empty()) {
            self.clear();
        }
    }

    pub fn try_prepare(&mut self, duplex: bool) -> Result<bool, Error> {
        self.direct();
        match &mut self.input {
            Input::Vacant(_) => Ok(false),
            Input::Chunk { active, .. } => {
                *active = true;
                Ok(true)
            }
            Input::Staged {
                proof,
                pending,
                target,
            } => {
                if duplex {
                    *target = None;
                }
                let stage = self.stage.staged_mut(proof);
                let required = target.unwrap_or(NonZero::<u32>::MIN).get() as usize;
                if stage.is_empty()
                    && let Some(chunk) = pending.take_if(|chunk| chunk.as_ref().len() >= required)
                {
                    self.input = Input::Chunk {
                        chunk,
                        active: true,
                    };
                    return Ok(true);
                }
                let room = if target.is_some() {
                    required.saturating_sub(stage.remaining())
                } else {
                    stage.spare()
                };
                Self::fill(stage, pending, room)?;
                Ok(stage.remaining() >= required)
            }
        }
    }

    pub fn try_preserve(
        &mut self,
        proof: B::Staged,
        target: Option<NonZero<u32>>,
    ) -> Result<bool, Error> {
        if let Input::Staged {
            target: current,
            pending,
            ..
        } = &mut self.input
        {
            *current = target;
            return Ok(pending.is_some());
        }
        let mut pending = match mem::replace(&mut self.input, Input::Vacant(PhantomData)) {
            Input::Chunk { chunk, .. } => Some(chunk),
            _ => None,
        };
        let room = pending.as_ref().map_or(0, |chunk| chunk.as_ref().len());
        let result = Self::fill(self.stage.staged_mut(&proof), &mut pending, room);
        let remains = pending.is_some();
        self.input = Input::Staged {
            proof,
            pending,
            target,
        };
        result.map(|()| remains)
    }

    fn fill(
        stage: &mut Buf<'d, B::Payer>,
        pending: &mut Option<C>,
        mut room: usize,
    ) -> Result<(), Error> {
        let Some(chunk) = pending else { return Ok(()) };
        let mut next = chunk.select().map_err(Either::Left)?;
        while let Some(head) = next {
            if room == 0 {
                return Ok(());
            }
            let bytes = head.source().as_ref();
            let part = bytes.get(..room).unwrap_or(bytes);
            stage.write_slice(part).map_err(Either::Right)?;
            let used = part.len();
            room -= used;
            next = head.consume_max(used);
        }
        *pending = None;
        Ok(())
    }
}

unsafe impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Source> hold::raw::Head
    for Duplex<'d, B, C>
{
    type First = Buf<'d, B::Payer>;
    type Second = C;

    fn head(&self) -> Option<Either<&Self::First, &Self::Second>> {
        match &self.input {
            Input::Vacant(_) => None,
            Input::Staged { proof, .. } => Some(Either::Left(self.stage.staged(proof))),
            Input::Chunk { chunk, .. } => Some(Either::Right(chunk)),
        }
    }
}

impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Source> AsRef<[u8]> for Duplex<'d, B, C> {
    fn as_ref(&self) -> &[u8] {
        hold::raw::Head::head(self).map_or(&[], super::bytes)
    }
}

unsafe impl<'d, B, C> hold::raw::Retain<'d> for Duplex<'d, B, C>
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

unsafe impl<'d, B: hold::raw::Stage<'d>, C: buffer::raw::Consume> buffer::raw::Consume
    for Duplex<'d, B, C>
{
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<MAX>>) {
        let (source, end) = prefix.into_parts();
        match &mut source.input {
            Input::Vacant(_) => {}
            Input::Staged { proof, target, .. } => {
                let stage = source.stage.staged_mut(proof);
                buffer::raw::Consume::consume(unsafe {
                    buffer::raw::Input::from_parts(stage, end)
                });
                *target = None;
            }
            Input::Chunk { chunk, .. } => {
                C::consume(unsafe { buffer::raw::Input::from_parts(chunk, end) });
            }
        }
    }
}
