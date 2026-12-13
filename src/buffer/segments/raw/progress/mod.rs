use crate::{
    buffer::{
        self,
        hold::Charge,
        resident,
        segments::{self, ranges},
        storage,
    },
    depot::arena::linked,
};
use std::{mem::take, num::NonZero, ops::ControlFlow, ptr};

mod claims;
pub(in crate::buffer::segments::raw) use claims::{Claim, Detached, Held, Walk};

pub(super) struct Front<'a, 'd>(
    pub(super) &'a mut ranges::Owned<'d>,
    pub(super) NonZero<usize>,
);

impl Front<'_, '_> {
    pub(super) fn pop(self) -> ControlFlow<()> {
        let Self(owner, len) = self;
        let next = owner.first + 1;
        if next == owner.end {
            return ControlFlow::Break(());
        }
        unsafe {
            owner.start = owner.span(next).0;
            owner.len = NonZero::new_unchecked(owner.len.get() - len.get());
        }
        owner.first = next;
        ControlFlow::Continue(())
    }
}

struct Row<'a, L> {
    claim: Claim<'a, segments::raw::Descriptor<L>>,
    node: &'a linked::raw::Node<segments::raw::Descriptor<L>>,
}

impl<L> Row<'_, L> {
    fn get_mut(&mut self) -> &mut segments::raw::Descriptor<L> {
        unsafe { &mut *self.node.value_ptr() }
    }
}

impl<L: super::Logical> Row<'_, L> {
    fn retire<T>(
        &mut self,
        member: &Claim<'_, T>,
        len: usize,
        resident: usize,
    ) -> ControlFlow<linked::raw::Index, linked::raw::Index> {
        let row = self.get_mut();
        let Some(next) = member.successor(row) else {
            let tail = row.links.tail_raw();
            drop(Claim(self.claim.0, self.claim.1).live());
            return ControlFlow::Break(tail);
        };
        unsafe { super::Suffix::new(row, next).removed(NonZero::<u32>::MIN, len, resident) }
            .advance();
        ControlFlow::Continue(next)
    }
}

pub(super) struct Head<'a, T, L> {
    row: Option<Row<'a, L>>,
    member: Claim<'a, T>,
}

impl<'d> Head<'_, segments::raw::Run<'d>, ()> {
    pub(super) unsafe fn pop(
        self,
        len: NonZero<usize>,
    ) -> (ControlFlow<Option<segments::raw::Run<'d>>>, usize) {
        let Some(row) = self.row else {
            let owner = self.member.take();
            return (
                ControlFlow::Break(None),
                buffer::Residency::resident(&owner),
            );
        };
        let mut offset = len.get();
        let (tail, (resident, _)) =
            unsafe { pop_plain::<true, 0>(row, self.member, &mut offset, []) };
        let next = match tail {
            Some(run) => ControlFlow::Break(Some(run)),
            None => ControlFlow::Continue(()),
        };
        (next, resident)
    }

    pub(super) unsafe fn prefix<const N: usize>(
        self,
        offset: &mut usize,
        targets: [&mut Charge; N],
    ) -> (Option<segments::raw::Run<'d>>, (usize, usize)) {
        match self.row {
            Some(row) => unsafe { pop_plain::<false, N>(row, self.member, offset, targets) },
            None => (None, (0, 0)),
        }
    }
}

unsafe fn pop_plain<'a, 'd, const FIRST: bool, const N: usize>(
    mut grant: Row<'a, ()>,
    mut member: Claim<'a, segments::raw::Run<'d>>,
    offset: &mut usize,
    mut targets: [&mut Charge; N],
) -> (Option<segments::raw::Run<'d>>, (usize, usize)) {
    let nodes = member.0;
    let mut released = (0, 0);
    loop {
        let stored = member.get_mut();
        let len = if FIRST { *offset } else { stored.len().get() };
        let Some(left) = offset.checked_sub(len) else {
            break;
        };
        *offset = left;
        let resident = buffer::Residency::resident(stored);
        let next = grant.retire(&member, len, resident);
        drop(member.take().into_storage().into_owner());
        if resident != 0 {
            for target in &mut targets {
                segments::raw::add_charge(target, len, resident, 1);
            }
        }
        released.0 += resident;
        released.1 += 1;
        member = match next {
            ControlFlow::Break(tail) => return (Some(Claim(nodes, tail).take()), released),
            ControlFlow::Continue(_) if left == 0 => break,
            ControlFlow::Continue(next) => Claim(nodes, next),
        };
    }
    (None, released)
}

impl<'d> Head<'_, segments::raw::Part<'d>, NonZero<u32>> {
    pub(super) unsafe fn pop<const N: usize>(
        self,
        len: NonZero<usize>,
        targets: &mut [&mut Charge; N],
    ) -> (ControlFlow<Option<segments::raw::Part<'d>>>, usize) {
        let Self { row, mut member } = self;
        let item = member.get_mut();
        if let segments::raw::Part::Ranges(owner, _) = item
            && Front(owner, len).pop().is_continue()
        {
            if N != 0 && buffer::Residency::resident(owner) != 0 {
                for target in targets {
                    segments::raw::add_charge(target, len.get(), 0, 0);
                }
            }
            let Some(mut grant) = row else {
                return (ControlFlow::Break(Some(member.take())), 0);
            };
            let row = grant.get_mut();
            row.totals.logical = unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
            row.totals.len = unsafe { NonZero::new_unchecked(row.totals.len.get() - len.get()) };
            return (ControlFlow::Continue(()), 0);
        }
        let resident = buffer::Residency::resident(item);
        let Some(mut grant) = row else {
            drop(member.take());
            return (ControlFlow::Break(None), resident);
        };
        let nodes = member.0;
        let next = grant.retire(&member, len.get(), resident);
        drop(member.take());
        match next {
            ControlFlow::Break(tail) => (
                ControlFlow::Break(Some(Claim(nodes, tail).take())),
                resident,
            ),
            ControlFlow::Continue(_) => (ControlFlow::Continue(()), resident),
        }
    }
}

pub(super) fn into_inline<'d, R: Copy>(
    part: segments::raw::Part<'d>,
    ranges: R,
) -> super::Data<'d, (), R> {
    match part {
        segments::raw::Part::Contiguous(owner) => super::Data::from(owner),
        segments::raw::Part::Ranges(owner, ()) => super::Data {
            state: segments::raw::State::Ranges { owner, ranges },
        },
    }
}

pub(in crate::buffer::segments) enum Progress {
    Input,
    Copying {
        offset: usize,
        output: storage::Owned,
    },
}

impl Progress {
    fn start(
        &mut self,
        len: NonZero<usize>,
    ) -> Result<(&mut usize, &mut storage::Owned), storage::AllocError> {
        let output = storage::Owned::try_with(len.get())?;
        *self = Self::Copying { offset: 0, output };
        let Self::Copying { offset, output } = self else {
            unreachable!("copy")
        };
        Ok((offset, output))
    }

    unsafe fn copy_span(
        offset: &mut usize,
        output: &mut storage::Owned,
        left: &mut usize,
        bytes: storage::NonEmpty<&[u8]>,
    ) -> ControlFlow<(), Option<NonZero<usize>>> {
        let len = bytes.len();
        let rest = len.get() - *offset;
        let amount = (*left).min(rest);
        let (written, spare) = buffer::raw::Exclusive::spare_parts(output);
        unsafe {
            ptr::copy_nonoverlapping(
                bytes.as_ref().as_ptr().add(*offset),
                spare.as_mut_ptr().cast::<u8>(),
                amount,
            );
        }
        *written += amount as u32;
        if amount == spare.len() {
            return ControlFlow::Break(());
        }
        if amount < rest {
            *offset += amount;
            return ControlFlow::Continue(None);
        }
        *offset = 0;
        *left -= amount;
        ControlFlow::Continue(Some(len))
    }

    /// # Safety
    /// self is Input or the continuation issued for this same source by this
    /// function. Neither value was changed independently during Copying.
    pub(super) unsafe fn try_step<'d, const RETAIN: bool>(
        &mut self,
        source: &mut Option<segments::raw::Data<'d, (), impl Copy>>,
        budget: NonZero<usize>,
        parts: &segments::Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        let Some(value) = source.as_mut() else {
            return Ok(ControlFlow::Break(storage::Shared::default()));
        };
        let mut left = budget.get();
        let output = 'done: {
            let (offset, output) = match &mut value.state {
                segments::raw::State::Plain(held) => {
                    let mut head = held.front();
                    let (offset, output) = match self {
                        Self::Copying { offset, output } => (offset, output),
                        Self::Input => {
                            let Some(row) = head.row.as_mut() else {
                                let run = head.member.take();
                                unsafe { Held::replace(ptr::read(&held.root), None, source) };
                                return Ok(ControlFlow::Break(run.into_storage()));
                            };
                            self.start(row.get_mut().totals.len)?
                        }
                    };
                    loop {
                        let bytes = storage::NonEmpty::from_run(head.member.get_mut());
                        let span = unsafe { Self::copy_span(offset, output, &mut left, bytes) };
                        let len = match span {
                            ControlFlow::Break(()) => break 'done output,
                            ControlFlow::Continue(None) => return Ok(ControlFlow::Continue(())),
                            ControlFlow::Continue(Some(len)) => len,
                        };
                        if let ControlFlow::Break(Some(run)) = unsafe { head.pop(len) }.0 {
                            unsafe {
                                Held::replace(ptr::read(&held.root), super::Data::from(run), value)
                            };
                            break (offset, output);
                        }
                        if left == 0 {
                            return Ok(ControlFlow::Continue(()));
                        }
                        head = held.front();
                    }
                }
                segments::raw::State::Ranged(held, ranges) => {
                    let mut head = held.front();
                    let (offset, output, mut bytes) = match self {
                        Self::Copying { offset, output } => {
                            (offset, output, head.member.get_mut().first())
                        }
                        Self::Input => match head.row.as_mut() {
                            Some(row) => {
                                let (offset, output) = self.start(row.get_mut().totals.len)?;
                                (offset, output, head.member.get_mut().first())
                            }
                            None => match head.member.get_mut() {
                                segments::raw::Part::Contiguous(run) => {
                                    let run = unsafe { ptr::read(run) };
                                    drop(unsafe {
                                        linked::raw::Vacant::detached(head.member.0, head.member.1)
                                    });
                                    unsafe { Held::replace(ptr::read(&held.root), None, source) };
                                    return Ok(ControlFlow::Break(run.into_storage()));
                                }
                                segments::raw::Part::Ranges(owner, ()) => {
                                    let (offset, output) = self.start(owner.len)?;
                                    (offset, output, storage::NonEmpty::from_range(owner))
                                }
                            },
                        },
                    };
                    loop {
                        let span = unsafe { Self::copy_span(offset, output, &mut left, bytes) };
                        let len = match span {
                            ControlFlow::Break(()) => break 'done output,
                            ControlFlow::Continue(None) => return Ok(ControlFlow::Continue(())),
                            ControlFlow::Continue(Some(len)) => len,
                        };
                        if let ControlFlow::Break(Some(part)) = unsafe { head.pop(len, &mut []) }.0
                        {
                            let tail = into_inline(part, *ranges);
                            unsafe { Held::replace(ptr::read(&held.root), tail, value) };
                            break (offset, output);
                        }
                        if left == 0 {
                            return Ok(ControlFlow::Continue(()));
                        }
                        head = held.front();
                        bytes = head.member.get_mut().first();
                    }
                }
                state => match self {
                    Self::Copying { offset, output } => (offset, output),
                    Self::Input => {
                        let len = match state {
                            segments::raw::State::Contiguous { owner, .. } => {
                                let len = owner.len();
                                if RETAIN
                                    || *parts == segments::Count::ONE
                                    || len.get() == buffer::Residency::resident(owner)
                                {
                                    let run = unsafe { ptr::read(owner) };
                                    unsafe { ptr::write(source, None) };
                                    return Ok(ControlFlow::Break(run.into_storage()));
                                }
                                len
                            }
                            segments::raw::State::Ranges { owner, .. } => owner.len,
                            _ => unreachable!("direct"),
                        };
                        self.start(len)?
                    }
                },
            };
            while left != 0 {
                match &mut value.state {
                    segments::raw::State::Contiguous { owner, .. } => {
                        let bytes = storage::NonEmpty::from_run(owner);
                        if unsafe { Self::copy_span(offset, output, &mut left, bytes) }.is_break() {
                            break 'done output;
                        }
                        return Ok(ControlFlow::Continue(()));
                    }
                    segments::raw::State::Ranges { owner, .. } => {
                        let bytes = storage::NonEmpty::from_range(owner);
                        match unsafe { Self::copy_span(offset, output, &mut left, bytes) } {
                            ControlFlow::Break(()) => break 'done output,
                            ControlFlow::Continue(None) => return Ok(ControlFlow::Continue(())),
                            ControlFlow::Continue(Some(len)) => {
                                let _ = Front(owner, len).pop();
                            }
                        }
                    }
                    _ => unreachable!("direct"),
                }
            }
            return Ok(ControlFlow::Continue(()));
        };
        let output = take(output).freeze();
        *self = Self::Input;
        drop(source.take());
        Ok(ControlFlow::Break(output.into()))
    }
}
