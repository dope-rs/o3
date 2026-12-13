use crate::{
    buffer::{
        self, segments,
        storage::{NonEmpty, inline, sealed},
        write::consume,
    },
    depot::arena::linked,
};
use std::{marker::PhantomData, num::NonZero, ops::ControlFlow, ptr};

pub(in crate::buffer::segments::raw) struct Retirement<P = ()> {
    place: P,
    amount: NonZero<usize>,
    kept: NonZero<usize>,
}

impl Retirement {
    pub(super) fn skip(
        lane: super::Lent<'_, '_>,
        amount: NonZero<usize>,
    ) -> Result<(), consume::Error> {
        let pool = lane.pool;
        let target = lane.live.as_mut().ok_or(consume::Error::empty(amount))?;
        let bound = segments::raw::Bound {
            root: pool,
            state: target.decode(),
        };
        let result = match bound.entry() {
            segments::raw::Occupied::Single(node) => {
                Single::skip(node.index(), node.get().len(), target, pool, amount)
            }
            segments::raw::Occupied::Multi(row) => {
                Multi::skip(row.index(), row.get().totals.len, target, pool, amount)
            }
        }?;
        if result.is_break() {
            *lane.live = None;
        }
        Ok(())
    }

    pub(in crate::buffer::segments::raw) fn copy<'d, const CAP: usize, L: buffer::raw::Length>(
        held: &mut Option<segments::raw::Held<segments::raw::Run<'d>>>,
        bytes: &mut inline::Bytes<CAP, L>,
    ) {
        let Some(source) = held else {
            return;
        };
        let Some(grant) = bytes.spare() else {
            return;
        };
        let result = match segments::raw::Bound::from(&*source).entry() {
            segments::raw::Occupied::Single(node) => {
                Single::copy(node.index(), node.get().len(), source, grant)
            }
            segments::raw::Occupied::Multi(row) => {
                Multi::copy(row.index(), row.get().totals.len, source, grant)
            }
        };
        if result.is_break() {
            drop(held.take().map(segments::raw::Held::into_parts));
        }
    }
}

trait Place<'a, 'd>: Sized {
    fn new(
        index: linked::raw::Index,
        target: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
    ) -> Self;

    fn skip(
        index: linked::raw::Index,
        whole: NonZero<usize>,
        target: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
        amount: NonZero<usize>,
    ) -> Result<ControlFlow<()>, consume::Error> {
        let kept = whole
            .get()
            .checked_sub(amount.get())
            .ok_or(consume::Error::new(amount, whole.get()))?;
        let place = Self::new(index, target, pool);
        let Some(kept) = NonZero::new(kept) else {
            place.drain(amount, &[]);
            return Ok(ControlFlow::Break(()));
        };
        Self::consume(
            Retirement {
                place,
                amount,
                kept,
            },
            &[],
        );
        Ok(ControlFlow::Continue(()))
    }

    fn copy<L: buffer::raw::Length>(
        index: linked::raw::Index,
        whole: NonZero<usize>,
        source: &'a mut segments::raw::Held<segments::raw::Run<'d>>,
        grant: NonEmpty<inline::Append<'_, L>>,
    ) -> ControlFlow<()> {
        let amount = grant.len();
        let mut grant = grant.into_storage();
        let fit = grant.fit(whole.get());
        let place = Self::new(index, &mut source.key, &source.root);
        let output = &[Output::from(grant.as_mut())];
        if fit.is_break() {
            place.drain(whole, output);
        } else {
            let Some(kept) = NonZero::new(whole.get() - amount.get()) else {
                unreachable!("grant")
            };
            Self::consume(
                Retirement {
                    place,
                    amount,
                    kept,
                },
                output,
            );
        }
        grant.commit();
        fit
    }

    fn drain<const N: usize>(self, whole: NonZero<usize>, output: &[Output<'_>; N]);

    fn consume<const N: usize>(step: Retirement<Self>, output: &[Output<'_>; N]);
}

struct Single<'a, 'd> {
    owner: Node<'a, 'd>,
}

struct Multi<'a, 'd> {
    row: linked::raw::Live<
        segments::raw::Descriptor,
        &'a linked::raw::Store<segments::raw::Descriptor>,
    >,
    target: &'a mut segments::raw::Live,
    pool: &'a segments::raw::Plain<'d>,
}

struct Output<'out> {
    start: *mut u8,
    loan: PhantomData<&'out mut [u8]>,
}

impl<'out> From<&'out mut [u8]> for Output<'out> {
    fn from(output: &'out mut [u8]) -> Self {
        Self {
            start: output.as_mut_ptr(),
            loan: PhantomData,
        }
    }
}

struct Partial<'a, 'd, 'out, const N: usize>(
    &'a mut segments::raw::Run<'d>,
    NonZero<usize>,
    usize,
    &'a [Output<'out>; N],
);

impl<const N: usize> Partial<'_, '_, '_, N> {
    fn apply(self) {
        let Self(owner, amount, offset, output) = self;
        unsafe {
            fill(output, offset, owner, amount.get());
            sealed::consume(owner, amount);
        }
    }
}

impl<'a, 'd> Place<'a, 'd> for Single<'a, 'd> {
    fn new(
        index: linked::raw::Index,
        _: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
    ) -> Self {
        Self {
            owner: segments::raw::Claim(&pool.nodes, index).live(),
        }
    }

    fn drain<const N: usize>(self, whole: NonZero<usize>, output: &[Output<'_>; N]) {
        let Self { owner } = self;
        unsafe { fill(output, 0, owner.get(), whole.get()) };
        drop(owner);
    }

    fn consume<const N: usize>(step: Retirement<Self>, output: &[Output<'_>; N]) {
        let mut owner = step.place.owner;
        Partial(owner.get_mut(), step.amount, 0, output).apply();
        let _ = unsafe { owner.into_index() };
    }
}

impl<'a, 'd> Place<'a, 'd> for Multi<'a, 'd> {
    fn new(
        index: linked::raw::Index,
        target: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
    ) -> Self {
        Self {
            row: segments::raw::Claim(&pool.rows, index).live(),
            target,
            pool,
        }
    }

    fn drain<const N: usize>(self, _: NonZero<usize>, output: &[Output<'_>; N]) {
        let Self { row, pool, .. } = self;
        let head = row.get().links.head_raw();
        Drain(pool, head, linked::raw::Index::NONE, output).run();
        drop(row);
    }

    fn consume<const N: usize>(step: Retirement<Self>, output: &[Output<'_>; N]) {
        let Retirement {
            place,
            amount,
            kept,
        } = step;
        let Self {
            mut row,
            target,
            pool,
        } = place;
        let mut head = row.get().links.head_raw();
        let mut owner = segments::raw::Claim(&pool.nodes, head).borrow();
        let mut len = owner.len().get();
        if amount.get() < len {
            Partial(owner, amount, 0, output).apply();
            row.get_mut().totals.len = kept;
            let _ = unsafe { row.into_index() };
            return;
        }
        let survivor = segments::raw::Live::tail(row.get());
        let tail = survivor.index();
        let last = segments::raw::Claim(&pool.nodes, tail).borrow();
        let last_len = last.len().get();
        if let Some(part) = last_len.checked_sub(kept.get()) {
            if let Some(part) = NonZero::new(part) {
                Partial(last, part, amount.get() - part.get(), output).apply();
            }
            *target = survivor;
            drop(row);
            Drain(pool, head, tail, output).run();
            return;
        }
        let mut left = amount;
        let mut removed = 0;
        let mut released = 0;
        loop {
            let offset = amount.get() - left.get();
            if left.get() < len {
                Partial(owner, left, offset, output).apply();
                break;
            }
            unsafe { fill(output, offset, owner, len) };
            released += buffer::Residency::resident(owner);
            removed += 1;
            drop(Head(pool, &mut head).take());
            let Some(rest) = NonZero::new(left.get() - len) else {
                break;
            };
            left = rest;
            owner = segments::raw::Claim(&pool.nodes, head).borrow();
            len = owner.len().get();
        }
        // SAFETY: the suffix exceeds the last node's extent, so at least two nodes remain.
        let record = row.get_mut();
        record.totals.nodes =
            unsafe { NonZero::new_unchecked(record.totals.nodes.get() - removed) };
        record.totals.len = kept;
        record.totals.resident -= released;
        unsafe { segments::raw::Suffix::new(record, head) }.install();
        let _ = unsafe { row.into_index() };
    }
}

unsafe fn fill<const N: usize>(
    output: &[Output<'_>; N],
    offset: usize,
    owner: &segments::raw::Run<'_>,
    amount: usize,
) {
    for dst in output {
        unsafe { ptr::copy_nonoverlapping(owner.as_ref().as_ptr(), dst.start.add(offset), amount) };
    }
}

type Node<'a, 'd> =
    linked::raw::Live<segments::raw::Run<'d>, &'a linked::raw::Store<segments::raw::Run<'d>>>;

struct Head<'a, 'd, 'h>(&'a segments::raw::Plain<'d>, &'h mut linked::raw::Index);

impl<'a, 'd> Head<'a, 'd, '_> {
    fn take(self) -> Node<'a, 'd> {
        let member = segments::raw::Claim(&self.0.nodes, *self.1);
        *self.1 = member.next();
        member.live()
    }
}

struct Drain<'a, 'd, 'out, const N: usize>(
    &'a segments::raw::Plain<'d>,
    linked::raw::Index,
    linked::raw::Index,
    &'a [Output<'out>; N],
);

impl<const N: usize> Drain<'_, '_, '_, N> {
    fn run(self) {
        let Self(pool, mut head, end, output) = self;
        let mut offset = 0;
        while head != end {
            let node = Head(pool, &mut head).take();
            let owner = node.get();
            let len = owner.len().get();
            unsafe { fill(output, offset, owner, len) };
            offset += len;
        }
    }
}
