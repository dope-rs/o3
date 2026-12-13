use std::{cell::Cell, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, tail},
    base::num::bounded,
    depot::{
        self,
        arena::linked::fifo::ends,
        index::Initialized,
        queue::{
            links,
            pool::fair::credit::{
                self,
                sealed::payload::{Account, Payloads, Wait, payment::Row},
            },
        },
    },
    mem,
};

type Index = bounded::raw::U32<0, { u32::MAX / 2 - 1 }>;
type Slot<'a, H, L> = (&'a Residents<H, L>, Index);
type Binding<'a, H, L> = (&'a Residents<H, L>, Index, L);

struct Header<H> {
    data: H,
    queues: [ends::Cell; 2],
}

#[derive(Clone, Copy)]
pub(in crate::depot::queue::pool::fair::credit::sealed) enum Life {
    Vacant,
    Active,
    Retired,
    Queued,
    Parked,
}

impl Life {
    pub(in crate::depot::queue::pool::fair::credit::sealed) fn is_writable(self) -> bool {
        matches!(self, Self::Vacant | Self::Active)
    }
}

pub(super) struct State<L> {
    ordinal: u32,
    lane: Cell<L>,
    next: Cell<u32>,
    life: Cell<Life>,
}

pub struct Residents<H, L = links::Index>(tail::raw::Block<Header<H>, Row<L>, NonZero<u32>>);

#[repr(transparent)]
pub struct Key<'a, H, L = links::Index>(tail::raw::Resident<'a, Header<H>, Row<L>, NonZero<u32>>);

impl<H, L> Copy for Key<'_, H, L> {}

impl<H, L> Clone for Key<'_, H, L> {
    fn clone(&self) -> Self {
        *self
    }
}

#[must_use]
pub struct Retiring<'a, H, L = links::Index, const RELEASED: bool = false> {
    key: Key<'a, H, L>,
    index: Index,
}

struct Posting<'a, H, L, const RELEASED: bool> {
    entry: Retiring<'a, H, L, RELEASED>,
    view: tail::raw::View<'a, Header<H>, Row<L>, NonZero<u32>>,
}

impl<H, L> Residents<H, L> {
    pub fn try_new(count: NonZero<u32>, header: H) -> Result<Self, alloc::Error>
    where
        L: Copy + From<links::Index>,
    {
        let memory = tail::Plan::try_new(count)?.try_allocate()?;
        let mut fill = memory.fill(Header {
            data: header,
            queues: [const { ends::Cell::empty() }; 2],
        });
        let lane = L::from(links::Index::ZERO);
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let ordinal = vacant.ordinal();
                    vacant.insert(Row::new(State {
                        ordinal,
                        lane: Cell::new(lane),
                        next: Cell::new(u32::MAX),
                        life: Cell::new(Life::Vacant),
                    }))
                }
                ControlFlow::Break(block) => return Ok(Self(block)),
            };
        }
    }

    pub(in crate::depot::queue::pool::fair::credit::sealed) fn extent(&self) -> NonZero<u32> {
        self.0.extent()
    }

    pub fn header(&self) -> &H {
        &tail::raw::View::new(&self.0).header().data
    }

    pub fn has_work(&self) -> bool {
        let queues = &tail::raw::View::new(&self.0).header().queues;
        !queues[0].is_empty() || !queues[1].is_empty()
    }

    pub fn pop<const RELEASED: bool>(&self) -> Option<Retiring<'_, H, L, RELEASED>> {
        let view = tail::raw::View::new(&self.0);
        let queue = &view.header().queues[RELEASED as usize];
        let front = queue.head()?;
        let index = unsafe { depot::raw::Compact::from_raw(front) };
        let key = Key(unsafe { tail::raw::Resident::new(view, front) });
        let state = &key.row().state;
        unsafe { depot::raw::EndsPop::advance(queue, state.next.get()) };
        if RELEASED {
            state.life.set(Life::Vacant);
        }
        Some(Retiring { key, index })
    }
}

impl<'a, H, L> Key<'a, H, L> {
    pub fn new(live: depot::raw::Proof<Slot<'a, H, L>, Initialized<Self>>) -> Self {
        let (owner, index) = live.into_inner();
        let view = tail::raw::View::new(&owner.0);
        Self(unsafe { tail::raw::Resident::new(view, index.get()) })
    }

    pub fn bind(live: depot::raw::Proof<Binding<'a, H, L>, Initialized<Self>>) -> Self
    where
        L: Copy,
    {
        let (owner, index, lane) = live.into_inner();
        let key = Self::new(unsafe { depot::raw::Proof::initialized((owner, index)) });
        key.row().state.lane.set(lane);
        key
    }

    pub(super) fn row(self) -> &'a Row<L> {
        self.0.get()
    }

    pub fn index(self) -> Index {
        unsafe { depot::raw::Compact::from_raw(self.row().state.ordinal) }
    }

    pub fn lane(self) -> L
    where
        L: Copy,
    {
        self.row().state.lane.get()
    }

    pub fn header(self) -> &'a H {
        &unsafe { self.0.view(self.row().state.ordinal) }
            .header()
            .data
    }

    pub fn is_vacant(self) -> bool {
        matches!(self.row().state.life.get(), Life::Vacant)
    }

    pub(in crate::depot::queue::pool::fair::credit) fn park(self) {
        self.row().state.life.set(Life::Parked);
    }

    pub(in crate::depot::queue::pool::fair::credit::sealed) fn life(self) -> Life {
        self.row().state.life.get()
    }

    pub fn is_held(self) -> bool {
        self.row().is_held()
    }

    pub(super) fn activate<const FIRST: bool>(self) {
        if FIRST || self.is_vacant() {
            self.row().state.life.set(Life::Active);
        }
    }
}

impl<'a, H> Key<'a, credit::Header<'_, H>> {
    pub(super) fn balance(self) -> (&'a Payloads, &'a Account, &'a H) {
        unsafe { self.header().balance(self.lane()) }
    }

    pub fn data(self) -> &'a H {
        self.balance().2
    }

    pub(super) fn refund<const WAKE: bool>(self, amount: impl mem::raw::Amount<3, usize>)
    where
        &'a H: mem::Return<Item = ()>,
    {
        let (pool, account, target) = self.balance();
        pool.refund(account, amount);
        if WAKE
            && matches!(account.waiting.get(), Some(Wait::Local(index)) if index == self.index().get())
        {
            account.waiting.set(None);
            mem::Return::return_item(target, ());
        }
    }

    pub(super) fn settle(self, amount: impl mem::raw::Amount<3, usize>) -> Option<&'a H> {
        let post = Retiring::<_, _, true> {
            key: self,
            index: self.index(),
        }
        .posting();
        let (pool, account, target) = unsafe { post.view.header().data.balance(self.lane()) };
        pool.refund(account, amount);
        if !matches!(self.row().state.life.get(), Life::Retired) || self.is_held() {
            return None;
        }
        post.push();
        Some(target)
    }
}

impl<H, L, const RELEASED: bool> Posting<'_, H, L, RELEASED> {
    fn push(self) {
        let Self { entry, view } = self;
        let index = entry.index.get();
        let state = &entry.key.row().state;
        if RELEASED {
            state.life.set(Life::Queued);
        }
        let queue = &view.header().queues[RELEASED as usize];
        let previous = queue.back();
        state.next.set(u32::MAX);
        if let Some(tail) = previous {
            unsafe { view.as_slice().get_unchecked(tail as usize) }
                .state
                .next
                .set(index);
        }
        ends::Cell::push_back(unsafe { depot::raw::Proof::insert(queue, index, previous) });
    }
}

impl<'a, H, L, const RELEASED: bool> Retiring<'a, H, L, RELEASED> {
    fn posting(self) -> Posting<'a, H, L, RELEASED> {
        Posting {
            view: unsafe { self.key.0.view(self.index.get()) },
            entry: self,
        }
    }

    pub fn key(&self) -> Key<'a, H, L> {
        self.key
    }

    pub fn index(&self) -> Index {
        self.index
    }
}

impl<'a, H, L> Retiring<'a, H, L> {
    pub fn new(detached: depot::raw::Proof<Slot<'a, H, L>, Initialized<Self>>) -> Self {
        let (owner, index) = detached.into_inner();
        Self {
            key: Key::new(unsafe { depot::raw::Proof::initialized((owner, index)) }),
            index,
        }
    }

    pub fn defer(self) {
        self.posting().push();
    }

    pub fn retire(self) -> ControlFlow<()> {
        let life = &self.key.row().state.life;
        match life.get() {
            Life::Vacant => return ControlFlow::Continue(()),
            Life::Retired | Life::Queued => return ControlFlow::Break(()),
            Life::Active if self.key.is_held() => {
                life.set(Life::Retired);
                return ControlFlow::Break(());
            }
            Life::Parked | Life::Active => (),
        }
        life.set(Life::Vacant);
        ControlFlow::Continue(())
    }
}

const _: () = {
    const WORD: usize = size_of::<usize>();
    assert!(size_of::<Row<links::Index>>() == 7 * WORD);
    assert!(size_of::<Residents<()>>() == WORD);
    assert!(size_of::<Option<Key<'_, ()>>>() == WORD);
    assert!(size_of::<Retiring<'_, ()>>() == 2 * WORD);
};
