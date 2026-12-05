use crate::{
    buffer::{self, resident, segments::Count, storage},
    depot::arena::linked,
    mem::Rejected,
};
use std::{convert::Infallible, mem::replace, num::NonZero, ops::ControlFlow, ptr};
mod cursor;
mod cut;
mod data;
mod header;
mod iter;
mod key;
mod part;
mod view;
pub use cursor::Cursor;
pub use cut::Cut;
use cut::{Boundary, Prefix, Selection, Split};
pub use data::Data;
pub use header::Header;
pub(super) use header::Space;
use header::{Descriptor, Logical, Totals};
pub use iter::Iter;
pub use key::Key;
use key::{Occupied, State};
pub use part::Part;
use part::{Group, add_charge, charge_key, release_key};
pub use view::View;

pub struct Normalize<'d, R: Copy = ()> {
    source: Option<Data<'d, (), R>>,
    progress: Progress,
}

impl<'d, R: Copy> From<Option<Data<'d, (), R>>> for Normalize<'d, R> {
    fn from(source: Option<Data<'d, (), R>>) -> Self {
        Self {
            source,
            progress: Progress::Input,
        }
    }
}

impl<'d, R: Copy> Normalize<'d, R> {
    pub fn try_step<const RETAIN: bool>(
        &mut self,
        budget: NonZero<usize>,
        parts: &Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        // SAFETY: these private fields remain one unchanged normalization.
        unsafe {
            self.progress
                .try_step::<RETAIN>(&mut self.source, budget, parts)
        }
    }
}

type Run<'d> = storage::NonEmpty<storage::Shared<resident::State<'d>>>;
type Plain<'d> = Header<Run<'d>>;
type Ranged<'d> = Header<Part<'d>, NonZero<u32>>;

/// One exclusively owned partition of a borrowed segment pool.
pub struct Partition<'pool, 'd> {
    root: &'pool Plain<'d>,
    key: Key,
}

impl<'pool, 'd> Partition<'pool, 'd> {
    pub fn new(root: &'pool Plain<'d>) -> Self {
        Self {
            root,
            key: Key::EMPTY,
        }
    }

    pub fn count(&self) -> Count {
        unsafe { self.root.count(&self.key) }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        unsafe { self.root.contiguous(&self.key) }
    }

    pub fn len(&self) -> usize {
        unsafe { self.root.len(&self.key) }
    }

    pub fn chunks(&self) -> Cursor<'_, 'd, Infallible> {
        unsafe { Cursor::from_key(self.root, &self.key) }
    }

    pub fn try_push(&mut self, owner: Run<'d>) -> Result<(), Rejected<Run<'d>, super::Error>> {
        unsafe { self.key.try_insert(self.root, owner) }
    }

    /// Reuses the last input slot when the replacement is nonempty.
    pub fn try_replace(
        &mut self,
        owner: Option<Run<'d>>,
    ) -> Result<(), Rejected<Run<'d>, super::Error>> {
        let Some(owner) = owner else {
            unsafe { replace(&mut self.key, Key::EMPTY).clear(self.root) };
            return Ok(());
        };
        match self.key.state() {
            None => return self.try_push(owner),
            Some(Occupied::Single(index)) => unsafe { *self.root.nodes.value_ptr(index) = owner },
            Some(Occupied::Multi(index)) => {
                let row = unsafe { linked::raw::Live::detached(&self.root.rows, index) };
                let mut head = row.get().links.head_raw();
                let tail = row.get().links.tail_raw();
                while head != tail {
                    let node = unsafe { linked::raw::Live::detached(&self.root.nodes, head) };
                    head = unsafe { self.root.nodes.next(head) };
                    drop(node);
                }
                unsafe { *self.root.nodes.value_ptr(tail) = owner };
                self.key = Key::single(tail);
            }
        }
        Ok(())
    }
}

impl Drop for Partition<'_, '_> {
    fn drop(&mut self) {
        // SAFETY: the original pool outlives the sole key and its last byte loan.
        unsafe { self.key.clear(self.root) };
    }
}

pub enum Progress {
    Input,
    Copying {
        offset: usize,
        output: storage::Owned,
    },
}

impl Progress {
    /// # Safety
    /// self is Input or the continuation issued for this same source by this
    /// function. Neither value was changed independently during Copying.
    pub unsafe fn try_step<'d, const RETAIN: bool>(
        &mut self,
        source: &mut Option<Data<'d, (), impl Copy>>,
        budget: NonZero<usize>,
        parts: &Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        loop {
            match &mut *self {
                Progress::Input => {
                    let input = ptr::from_mut(source);
                    let Some(value) = source.as_mut() else {
                        return Ok(ControlFlow::Break(
                            storage::Shared::<resident::State<'_>>::default(),
                        ));
                    };
                    let len = match &mut value.state {
                        State::Contiguous { owner, .. } => {
                            let len = owner.len().get();
                            if RETAIN
                                || *parts == Count::ONE
                                || len == buffer::Residency::resident(owner)
                            {
                                let owner = unsafe { ptr::read(owner) };
                                unsafe { ptr::write(input, None) };
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            len
                        }
                        State::Ranges { owner, .. } => owner.len.get(),
                        State::Plain { root, key } => match unsafe { key.occupied() } {
                            Occupied::Single(index) => {
                                let owner = unsafe { root.get().nodes.take::<_, true>(index) };
                                let original = unsafe { ptr::read(root) };
                                unsafe { ptr::write(input, None) };
                                drop(original);
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            Occupied::Multi(index) => {
                                unsafe { root.get().rows.value(index) }.totals.len.get()
                            }
                        },
                        State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                            Occupied::Single(index) => {
                                let metadata = unsafe { &*ptr::from_ref(root.get()) };
                                match unsafe { &mut *metadata.nodes.value_ptr(index) } {
                                    Part::Contiguous(owner) => {
                                        let owner = unsafe { ptr::read(owner) };
                                        let original = unsafe { ptr::read(root) };
                                        unsafe {
                                            ptr::write(input, None);
                                            metadata.nodes.set_next(index, index);
                                        }
                                        drop(unsafe {
                                            linked::raw::Vacant::detached(&metadata.nodes, index)
                                        });
                                        drop(original);
                                        return Ok(ControlFlow::Break(owner.into_storage()));
                                    }
                                    Part::Ranges(owner, _) => owner.len.get(),
                                }
                            }
                            Occupied::Multi(index) => {
                                unsafe { root.get().rows.value(index) }.totals.len.get()
                            }
                        },
                    };
                    let output = storage::Owned::try_with(len)?;
                    *self = Progress::Copying { offset: 0, output };
                }
                Progress::Copying { offset, output } => {
                    let mut left = budget.get();
                    while let Some(value) = source.as_ref() {
                        let bytes = value.front();
                        let len = bytes.len().get();
                        let rest = len - *offset;
                        let amount = left.min(rest);
                        let (written, spare) = buffer::raw::Exclusive::spare_parts(output);
                        let complete = amount == spare.len();
                        unsafe {
                            ptr::copy_nonoverlapping(
                                bytes.as_ref().as_ptr().add(*offset),
                                spare.as_mut_ptr().cast::<u8>(),
                                amount,
                            );
                        }
                        *written += amount as u32;
                        if complete {
                            break;
                        }
                        if amount < rest {
                            *offset += amount;
                            return Ok(ControlFlow::Continue(()));
                        }
                        unsafe { Data::pop_front::<0>(source, len, []) };
                        *offset = 0;
                        left -= amount;
                        if left == 0 {
                            return Ok(ControlFlow::Continue(()));
                        }
                    }
                    let output = unsafe { ptr::read(output) };
                    unsafe { ptr::write(self, Progress::Input) };
                    let output = output.freeze();
                    drop(source.take());
                    return Ok(ControlFlow::Break(output.into()));
                }
            }
        }
    }
}
