use crate::{
    base,
    buffer::{
        self, resident,
        segments::{Count, ranges},
        storage::{self, inline},
    },
    alloc,
    depot::arena::linked,
    mem::{self, rc},
};
use std::{
    convert::Infallible,
    marker::PhantomData,
    mem::ManuallyDrop,
    num::NonZero,
    ops::ControlFlow,
    ptr,
};
mod cursor;
mod cut;
mod data;
mod header;
mod iter;
mod lane;
mod part;
mod view;
pub use cursor::Cursor;
pub use cut::Cut;
use cut::{Boundary, Selection, Split};
pub use data::Data;
pub use header::Header;
pub(super) use header::Space;
use header::{Descriptor, Logical, Measure, Total, Totals};
pub use iter::Iter;
pub use lane::Lane;
use lane::{Bound, Live, Occupied, State};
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
pub struct Retained<'d, const IMPORT: bool = false> {
    held: Option<Held<Run<'d>>>,
}

#[derive(Debug)]
struct Held<T, L = ()> {
    root: mem::raw::Owner<Header<T, L>>,
    key: Live,
}

const _: () = assert!(size_of::<Held<Run<'static>>>() == 2 * size_of::<usize>());

impl<T, L> Held<T, L> {
    fn into_parts(self) -> (mem::raw::Owner<Header<T, L>>, Live) {
        let held = ManuallyDrop::new(self);
        unsafe { (ptr::read(&held.root), ptr::read(&held.key)) }
    }
}

impl<T, L> Drop for Held<T, L> {
    fn drop(&mut self) {
        unsafe { self.key.decode().clear(&*self.root) };
    }
}

impl<'d, const IMPORT: bool> Retained<'d, IMPORT> {
    pub const fn new() -> Self {
        Self { held: None }
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_none()
    }

    pub fn len(&self) -> usize {
        match &self.held {
            Some(held) => Bound::from(held).len().get(),
            None => 0,
        }
    }

    pub fn count(&self) -> Count {
        match &self.held {
            Some(held) => Bound::from(held).count(),
            None => Count::EMPTY,
        }
    }

    pub fn usage(&self) -> super::Plan {
        let (segments, chains) = match &self.held {
            None => (0, 0),
            Some(held) => match held.key.decode() {
                Occupied::Single(_) => (1, 0),
                Occupied::Multi(index) => {
                    // SAFETY: this key owns this live descriptor in the retained pool.
                    let row = unsafe { held.root.rows.value(index) };
                    (row.totals.nodes.get() as usize, 1)
                }
            },
        };
        super::Plan { segments, chains }
    }

    pub fn chunks(&self) -> Cursor<'_, 'd, Infallible> {
        match &self.held {
            Some(held) => Cursor::plain(Bound::from(held)),
            None => Cursor::empty(),
        }
    }

    pub fn copy_prefix<const CAP: usize, L: buffer::raw::Length>(
        &mut self,
        bytes: &mut inline::Bytes<CAP, L>,
    ) {
        let Some(held) = &mut self.held else {
            return;
        };
        if lane::Retirement::copy(held, bytes).is_break() {
            drop(self.held.take().map(Held::into_parts));
        }
    }
}

impl<'d> Retained<'d> {
    fn held(root: mem::raw::Owner<Plain<'d>>, key: Live) -> Self {
        Self {
            held: Some(Held { root, key }),
        }
    }

    pub fn take(&mut self) -> Option<Data<'d, Infallible, Infallible>> {
        Some(Data {
            state: State::Plain(self.held.take()?),
        })
    }

    /// # Safety
    /// Both nonempty partitions belong to the same pool.
    pub unsafe fn try_join(&mut self, source: &mut Self) -> Result<(), super::Error> {
        let Some(right) = &source.held else {
            return Ok(());
        };
        let Some(left) = &mut self.held else {
            self.held = source.held.take();
            return Ok(());
        };
        let total = Bound::from(&*left)
            .totals()
            .try_join(Bound::from(right).totals())?;
        let (old, right) = (left.key.decode(), right.key.decode());
        unsafe { right.append::<_, _, 0>(&*left.root, &mut left.key, Some(old), [], total) }?;
        drop(source.held.take().map(Held::into_parts));
        Ok(())
    }

    pub fn try_move(
        &mut self,
        target: &mut Retained<'d, true>,
        first: &Inbox<'d>,
        limit: usize,
    ) -> Result<usize, super::Error> {
        let Some(held) = &mut self.held else {
            return Ok(0);
        };
        let whole = Bound::from(&*held).len().get();
        let Some(amount) = NonZero::new(limit.min(whole)) else {
            return Ok(0);
        };
        let prefix = (amount.get() < whole).then_some(amount);
        match &mut target.held {
            Some(existing) => unsafe {
                lane::try_move(lane::Existing::from(existing), held, prefix)
            }?,
            vacant @ None => {
                let (root, key) =
                    unsafe { lane::try_move(lane::Fresh(&first.0), held, prefix) }?;
                *vacant = Some(Held { root, key });
            }
        }
        if prefix.is_none() {
            drop(self.held.take().map(Held::into_parts));
        }
        Ok(amount.get())
    }
}

impl<const IMPORT: bool> Default for Retained<'_, IMPORT> {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = {
    assert!(size_of::<Retained<'static>>() == 2 * size_of::<usize>());
    assert!(size_of::<Retained<'static, true>>() == 2 * size_of::<usize>());
};

pub struct Inbox<'d>(mem::raw::Owner<Plain<'d>>);

impl<'d> Inbox<'d> {
    pub fn try_new(plan: super::Plan) -> Result<Self, alloc::Error> {
        Ok(Self(Plain::try_new(plan)?))
    }

    pub fn capacity(&self) -> super::Plan {
        self.0.capacity()
    }

    pub fn try_open(&self) -> Result<Lane<'d, mem::raw::Owner<Plain<'d>>, true>, rc::Error> {
        Ok(Lane {
            root: self.0.try_clone()?,
            live: None,
            life: PhantomData,
        })
    }
}

const _: () = assert!(size_of::<Inbox<'static>>() == size_of::<usize>());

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
                        State::Plain(Held { root, key }) => match key.decode() {
                            Occupied::Single(index) => {
                                let owner = unsafe { root.nodes.take::<_, true>(index) };
                                let original = unsafe { ptr::read(root) };
                                unsafe { ptr::write(input, None) };
                                drop(original);
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            Occupied::Multi(index) => {
                                unsafe { root.rows.value(index) }.totals.len.get()
                            }
                        },
                        State::Ranged(Held { root, key }, _) => match key.decode() {
                            Occupied::Single(index) => {
                                let metadata = unsafe { &*ptr::from_ref(&**root) };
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
                                unsafe { root.rows.value(index) }.totals.len.get()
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
