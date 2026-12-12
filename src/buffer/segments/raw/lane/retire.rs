use crate::{
    buffer::{
        self, segments,
        storage::{self, inline},
        write::consume,
    },
    depot::arena::linked::{self, fifo::ends},
};
use std::{marker::PhantomData, mem::replace, num::NonZero, ops::ControlFlow, ptr};

pub(in crate::buffer::segments::raw) struct Retirement<'out, const N: usize> {
    whole: NonZero<usize>,
    amount: NonZero<usize>,
    output: [Output<'out>; N],
}

impl Retirement<'_, 0> {
    pub(super) fn skip(
        lane: super::Lent<'_, '_>,
        amount: NonZero<usize>,
    ) -> Result<(), consume::Error> {
        let pool = lane.pool;
        let target = lane.live.as_mut().ok_or(consume::Error::empty(amount))?;
        let result = match target.decode() {
            segments::raw::Occupied::Single(index) => Single::new(index, target, pool).skip(amount),
            segments::raw::Occupied::Multi(index) => Multi::new(index, target, pool).skip(amount),
        }?;
        if result.is_break() {
            *lane.live = None;
        }
        Ok(())
    }
}

impl Retirement<'_, 1> {
    pub(in crate::buffer::segments::raw) fn copy<const CAP: usize, L: buffer::raw::Length>(
        held: &mut segments::raw::Held<segments::raw::Run<'_>>,
        bytes: &mut inline::Bytes<CAP, L>,
    ) -> ControlFlow<()> {
        let pool = &*held.root;
        let target = &mut held.key;
        match target.decode() {
            segments::raw::Occupied::Single(index) => Single::new(index, target, pool).copy(bytes),
            segments::raw::Occupied::Multi(index) => Multi::new(index, target, pool).copy(bytes),
        }
    }
}

trait Place: Sized {
    fn len(&self) -> NonZero<usize>;

    fn drain<const N: usize>(self, whole: NonZero<usize>, output: &[Output<'_>; N]);

    fn consume<const N: usize>(
        self,
        amount: NonZero<usize>,
        kept: NonZero<usize>,
        output: &[Output<'_>; N],
    );

    fn skip(self, amount: NonZero<usize>) -> Result<ControlFlow<()>, consume::Error> {
        let whole = self.len();
        consume::Error::check(amount.get(), whole.get())?;
        Ok(Retirement {
            whole,
            amount,
            output: [],
        }
        .apply(self))
    }

    fn copy<const CAP: usize, L: buffer::raw::Length>(
        self,
        bytes: &mut inline::Bytes<CAP, L>,
    ) -> ControlFlow<()> {
        let whole = self.len();
        let mut slot = bytes.fit(whole.get());
        let output = slot.as_mut();
        let Some(amount) = NonZero::new(output.len()) else {
            return ControlFlow::Continue(());
        };
        let result = Retirement {
            whole,
            amount,
            output: [Output::from(output)],
        }
        .apply(self);
        slot.commit();
        result
    }
}

struct Single<'a, 'd> {
    index: linked::raw::Index,
    owner: &'a mut segments::raw::Run<'d>,
    pool: &'a segments::raw::Plain<'d>,
}

struct Multi<'a, 'd> {
    index: linked::raw::Index,
    row: &'a mut segments::raw::Descriptor,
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

impl<const N: usize> Retirement<'_, N> {
    fn apply<P: Place>(self, place: P) -> ControlFlow<()> {
        let Self {
            whole,
            amount,
            output,
        } = self;
        match NonZero::new(whole.get() - amount.get()) {
            None => {
                place.drain(whole, &output);
                ControlFlow::Break(())
            }
            Some(kept) => {
                place.consume(amount, kept, &output);
                ControlFlow::Continue(())
            }
        }
    }
}

impl<'a, 'd> Single<'a, 'd> {
    fn new(
        index: linked::raw::Index,
        _: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
    ) -> Self {
        Self {
            index,
            owner: unsafe { &mut *pool.nodes.value_ptr(index) },
            pool,
        }
    }
}

impl Place for Single<'_, '_> {
    fn len(&self) -> NonZero<usize> {
        self.owner.len()
    }

    fn drain<const N: usize>(self, whole: NonZero<usize>, output: &[Output<'_>; N]) {
        unsafe {
            let node = linked::raw::Live::detached(&self.pool.nodes, self.index);
            fill(output, 0, node.get(), whole.get());
        }
    }

    fn consume<const N: usize>(
        self,
        amount: NonZero<usize>,
        _: NonZero<usize>,
        output: &[Output<'_>; N],
    ) {
        unsafe {
            fill(output, 0, self.owner, amount.get());
            storage::raw::consume(self.owner, amount);
        }
    }
}

impl<'a, 'd> Multi<'a, 'd> {
    fn new(
        index: linked::raw::Index,
        target: &'a mut segments::raw::Live,
        pool: &'a segments::raw::Plain<'d>,
    ) -> Self {
        Self {
            index,
            row: unsafe { &mut *pool.rows.value_ptr(index) },
            target,
            pool,
        }
    }
}

impl Place for Multi<'_, '_> {
    fn len(&self) -> NonZero<usize> {
        self.row.totals.len
    }

    fn drain<const N: usize>(self, _: NonZero<usize>, output: &[Output<'_>; N]) {
        unsafe {
            let row = linked::raw::Live::detached(&self.pool.rows, self.index);
            let head = row.get().links.head_raw();
            drain_before(self.pool, head, linked::raw::Index::NONE, output);
        }
    }

    fn consume<const N: usize>(
        self,
        amount: NonZero<usize>,
        kept: NonZero<usize>,
        output: &[Output<'_>; N],
    ) {
        let Self {
            index,
            row,
            target,
            pool,
        } = self;
        let mut head = row.links.head_raw();
        let mut owner = unsafe { &mut *pool.nodes.value_ptr(head) };
        let mut len = owner.len().get();
        if amount.get() < len {
            unsafe {
                fill(output, 0, owner, amount.get());
                storage::raw::consume(owner, amount);
            }
            row.totals.len = kept;
            return;
        }
        let tail = row.links.tail_raw();
        let last = unsafe { &mut *pool.nodes.value_ptr(tail) };
        let last_len = last.len().get();
        if let Some(part) = last_len.checked_sub(kept.get()) {
            if let Some(part) = NonZero::new(part) {
                unsafe {
                    fill(output, amount.get() - part.get(), last, part.get());
                    storage::raw::consume(last, part);
                }
            }
            *target = segments::raw::Live::single(tail);
            drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
            unsafe { drain_before(pool, head, tail, output) };
            return;
        }
        let mut offset = 0;
        let mut removed = 0;
        let mut released = 0;
        loop {
            let left = amount.get() - offset;
            unsafe { fill(output, offset, owner, left.min(len)) };
            if left < len {
                unsafe { storage::raw::consume(owner, NonZero::new_unchecked(left)) };
                break;
            }
            let next = unsafe { pool.nodes.next(head) };
            released += buffer::Residency::resident(owner);
            removed += 1;
            drop(unsafe { linked::raw::Live::detached(&pool.nodes, replace(&mut head, next)) });
            if left == len {
                break;
            }
            offset += len;
            owner = unsafe { &mut *pool.nodes.value_ptr(head) };
            len = owner.len().get();
        }
        // SAFETY: the suffix exceeds the last node's extent, so at least two nodes remain.
        row.links = unsafe { ends::Exclusive::from_ends(head, tail) };
        row.totals.nodes = unsafe { NonZero::new_unchecked(row.totals.nodes.get() - removed) };
        row.totals.len = kept;
        row.totals.resident -= released;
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

unsafe fn drain_before<const N: usize>(
    pool: &segments::raw::Plain<'_>,
    mut head: linked::raw::Index,
    end: linked::raw::Index,
    output: &[Output<'_>; N],
) {
    let mut offset = 0;
    while head != end {
        let node = unsafe { linked::raw::Live::detached(&pool.nodes, head) };
        head = unsafe { pool.nodes.next(head) };
        let owner = node.get();
        let len = owner.len().get();
        unsafe { fill(output, offset, owner, len) };
        offset += len;
    }
}
