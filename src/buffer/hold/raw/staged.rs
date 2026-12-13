use std::ops::ControlFlow;

use crate::{
    base::{Either, num::bounded},
    buffer::{
        self,
        bytes::bounded::{MAX, Source, Value},
        hold::{self, limits},
        pool::{self, owners},
        resident,
        storage::{Owned, Shared, provided},
        write::consume::{self, Consume, scope},
    },
    mem::slot,
};

type Count = bounded::raw::U32<0, { MAX as u32 }>;
type Pooled<'w> = Shared<Option<owners::Edge<owners::Plain, pool::Borrowed<'w>>>>;
type Plain<'d, A> = Value<Shared<provided::raw::Owner<'d, A, ()>>>;

pub struct Staged<'w, 'd, A: provided::raw::Bill = provided::raw::Open> {
    staged: Option<Value<Pooled<'w>>>,
    plain: Option<Plain<'d, A>>,
    total: Count,
}

impl<'w, 'd> Staged<'w, 'd> {
    pub fn from_plain(plain: Plain<'d, provided::raw::Open>) -> Option<Self> {
        let total = Count::from(&plain);
        (total.get() != 0).then_some(Self {
            staged: None,
            plain: Some(plain),
            total,
        })
    }

    pub fn try_new(
        staged: Pooled<'w>,
        plain: Plain<'d, provided::raw::Open>,
    ) -> Result<Self, Either<bounded::Error, bounded::Error>> {
        let first = bounded::Usize::<MAX>::ZERO
            .try_add(staged.as_ref().len())
            .map_err(Either::Left)?;
        let tail = plain.as_ref().len();
        let (plain, total) = if tail == 0 {
            (None, first)
        } else {
            (Some(plain), first.try_add(tail).map_err(Either::Right)?)
        };
        Ok(Self {
            staged: (first.get() != 0).then_some(Value(staged)),
            plain,
            total: total.into_u32(),
        })
    }

    pub fn bill<A: provided::raw::Bill>(self) -> Staged<'w, 'd, A> {
        Staged {
            staged: self.staged,
            plain: self.plain.map(Plain::bill),
            total: self.total,
        }
    }
}

impl<A: provided::raw::Bill> Staged<'_, '_, A> {
    pub const fn total(&self) -> Count {
        self.total
    }

    pub fn select(&mut self) -> Option<hold::raw::Selected<'_, Self>> {
        let len = self.staged.as_ref().map_or(self.total, Count::from);
        hold::raw::Selected::new(self, len.get())
    }

    pub fn successor(&mut self) -> Option<hold::raw::Selected<'_, Self>> {
        self.staged.take()?;
        self.total = self.plain.as_ref().map_or(Count::exact::<0>(), Count::from);
        let len = self.total.get();
        hold::raw::Selected::new(self, len)
    }

    fn debit(&mut self, used: usize) {
        self.total = unsafe { Count::from_proven(self.total.get() - used as u32) };
        if self
            .staged
            .as_ref()
            .is_some_and(|head| head.as_ref().is_empty())
        {
            self.staged = None;
        }
    }
}

impl<A: provided::raw::Bill> AsRef<[u8]> for Staged<'_, '_, A> {
    fn as_ref(&self) -> &[u8] {
        hold::raw::Head::head(self).map_or(&[], super::bytes)
    }
}

impl<A: provided::raw::Bill> Consume for Staged<'_, '_, A> {
    fn remaining(&self) -> usize {
        self.as_ref().len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        if let Some(first) = &mut self.staged {
            first.try_consume(amount)?;
        } else if let Some(plain) = &mut self.plain {
            plain.try_consume(amount)?;
        } else {
            return consume::Error::check(amount, 0);
        }
        self.debit(amount);
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let used = if let Some(first) = &mut self.staged {
            first.consume_max(max)
        } else {
            self.plain
                .as_mut()
                .map_or(0, |plain| plain.consume_max(max))
        };
        self.debit(used);
        used
    }
}

unsafe impl<A: provided::raw::Bill> buffer::raw::Consume for Staged<'_, '_, A> {
    fn consume<const LIMIT: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<LIMIT>>) {
        let (cursor, end) = prefix.into_parts();
        let used = end.count().get() as usize;
        if let Some(first) = &mut cursor.staged {
            buffer::raw::Consume::consume(unsafe { buffer::raw::Input::from_parts(first, end) });
        } else if let Some(plain) = &mut cursor.plain {
            buffer::raw::Consume::consume(unsafe { buffer::raw::Input::from_parts(plain, end) });
        }
        cursor.debit(used);
    }
}

unsafe impl<'w, 'd, A: provided::raw::Bill> hold::raw::Head for Staged<'w, 'd, A> {
    type First = Value<Pooled<'w>>;
    type Second = Plain<'d, A>;

    fn head(&self) -> Option<Either<&Self::First, &Self::Second>> {
        if let Some(first) = &self.staged {
            Some(Either::Left(first))
        } else {
            self.plain.as_ref().map(Either::Right)
        }
    }
}

impl<A: provided::raw::Bill> Source for buffer::View<'_, Staged<'_, '_, A>> {}

unsafe impl<'d, A: provided::raw::Bill> hold::raw::Retain<'d> for Staged<'_, 'd, A> {
    type Payer = A::Payer;

    fn try_copy<'p, T: From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, A::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        let source = buffer::raw::Slices::from_source(&view);
        Ok(Owned::try_copy(source, budget.any(), out)?)
    }

    fn try_retain<'p, T: From<Shared<hold::Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, A::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        match hold::raw::Head::project(view) {
            Some(Either::Left(first)) => hold::raw::Retain::try_retain(first, budget.any(), out),
            Some(Either::Right(plain)) => hold::raw::Retain::try_retain(plain, budget, out),
            None => Ok(out.insert(T::from(Shared::<hold::Owner<'_>>::EMPTY))),
        }
    }

    fn try_share<'p, T: From<Shared<hold::Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, A::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> hold::raw::Probe<'p, T, B> {
        match hold::raw::Head::project(view) {
            Some(Either::Left(first)) => {
                hold::raw::Retain::try_share(first, budget.any(), limit, out)
            }
            Some(Either::Right(plain)) => hold::raw::Retain::try_share(plain, budget, limit, out),
            None => Ok(ControlFlow::Break(out)),
        }
    }
}

const _: () = assert!(
    size_of::<Staged<'_, '_>>()
        <= size_of::<Option<Pooled<'_>>>()
            + size_of::<Option<Plain<'_, provided::raw::Open>>>()
            + size_of::<usize>()
);
