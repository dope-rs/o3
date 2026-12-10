use crate::{
    base,
    buffer::{
        self, resident,
        segments::{Count, ranges},
        storage::{self, inline},
    },
    depot::arena::linked,
    mem::{self, Rejected},
};
use std::{
    convert::Infallible,
    mem::{MaybeUninit, replace},
    num::NonZero,
    ops::ControlFlow,
    ptr,
};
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
use cut::{Boundary, Selection, Split};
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
type Frozen<'a, 'd, N> = base::Either<
    Run<'d>,
    buffer::raw::Input<mem::raw::Owner<ranges::raw::Header<'d>>, &'a [(N, N)]>,
>;
type Plain<'d> = Header<Run<'d>>;
type Ranged<'d> = Header<Part<'d>, NonZero<u32>>;

/// A segment partition which retains its pool only while it contains bytes.
#[derive(Debug)]
pub struct Retained<'d> {
    root: MaybeUninit<mem::raw::Owner<Plain<'d>>>,
    key: Key,
}

impl<'d> Retained<'d> {
    pub const fn new() -> Self {
        Self {
            root: MaybeUninit::uninit(),
            key: Key::EMPTY,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }

    fn pool(&self) -> Option<&Plain<'d>> {
        if self.key.is_empty() {
            None
        } else {
            // SAFETY: publishing the first key installs its edge in the same partition.
            Some(unsafe { self.root.assume_init_ref() }.get())
        }
    }

    pub fn len(&self) -> usize {
        match self.pool() {
            Some(pool) => unsafe { pool.len(&self.key) },
            None => 0,
        }
    }

    pub fn count(&self) -> Count {
        match self.pool() {
            Some(pool) => unsafe { pool.count(&self.key) },
            None => Count::EMPTY,
        }
    }

    pub fn usage(&self) -> super::Plan {
        let (segments, chains) = match self.key.state() {
            None => (0, 0),
            Some(Occupied::Single(_)) => (1, 0),
            Some(Occupied::Multi(index)) => {
                // SAFETY: this key owns this live descriptor in the retained pool.
                let pool = unsafe { self.root.assume_init_ref() }.get();
                (
                    unsafe { pool.rows.value(index) }.totals.nodes.get() as usize,
                    1,
                )
            }
        };
        super::Plan { segments, chains }
    }

    pub fn chunks(&self) -> Cursor<'_, 'd, Infallible> {
        match self.pool() {
            Some(pool) => unsafe { Cursor::from_key(pool, &self.key) },
            None => Cursor::empty(),
        }
    }

    pub fn take(&mut self) -> Option<Data<'d, Infallible, Infallible>> {
        if self.key.is_empty() {
            return None;
        }
        let key = replace(&mut self.key, Key::EMPTY);
        // SAFETY: the nonempty key and its edge transfer together exactly once.
        Some(unsafe { key.into_data(self.root.assume_init_read()) })
    }

    /// # Safety
    /// Both nonempty partitions belong to the same pool.
    pub unsafe fn try_join(&mut self, source: &mut Self) -> Result<(), super::Error> {
        let Some(right) = source.key.state() else {
            return Ok(());
        };
        let Some(left) = self.key.state() else {
            self.root.write(unsafe { source.root.assume_init_read() });
            self.key = replace(&mut source.key, Key::EMPTY);
            return Ok(());
        };
        unsafe {
            let pool = self.root.assume_init_ref().get();
            self.key.join(pool, left, right)?;
            source.key = Key::EMPTY;
            source.root.assume_init_drop();
        }
        Ok(())
    }

    pub fn copy_prefix<const CAP: usize, L: buffer::raw::Length>(
        &mut self,
        bytes: &mut inline::Bytes<CAP, L>,
    ) {
        let Some(key) = self.key.state() else {
            return;
        };
        // SAFETY: the live partition owns its original backing edge.
        let root = unsafe { self.root.assume_init_ref() }.get();
        let whole = unsafe { key.len(root) }.get();
        let mut output = bytes.fit(whole);
        let target = output.as_mut();
        let Some(amount) = NonZero::new(target.len()) else {
            return;
        };
        unsafe {
            self.key
                .retire(root, key, amount, whole, [target.as_mut_ptr()]);
            if amount.get() == whole {
                self.root.assume_init_drop();
            }
        }
        output.commit();
    }

    /// # Safety
    /// Source and destination pools are distinct. A nonempty target retains its original pool.
    pub unsafe fn try_move(
        &mut self,
        target: &mut Self,
        first: &Plain<'d>,
        limit: usize,
    ) -> Result<usize, super::Error> {
        let Some(old) = self.key.state() else {
            return Ok(0);
        };
        let source = unsafe { self.root.assume_init_ref().get() };
        let whole = unsafe { old.len(source) }.get();
        let Some(amount) = NonZero::new(limit.min(whole)) else {
            return Ok(0);
        };
        let prefix = (amount.get() < whole).then_some(amount);
        let origin = (source, &mut self.key, old);
        unsafe {
            if target.key.is_empty() {
                target
                    .key
                    .try_move::<1>(first, origin, prefix, [&mut target.root])?;
            } else {
                let pool = target.root.assume_init_ref().get();
                target.key.try_move::<0>(pool, origin, prefix, [])?;
            }
            if prefix.is_none() {
                self.root.assume_init_drop();
            }
        }
        Ok(amount.get())
    }
}

impl Default for Retained<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Retained<'_> {
    fn drop(&mut self) {
        if let Some(pool) = self.pool() {
            unsafe {
                self.key.clear(pool);
                self.root.assume_init_drop();
            }
        }
    }
}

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

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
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
