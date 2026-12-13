use crate::depot::{
    self,
    arena::slab::{self, key},
    capacity,
    queue::pool::fair::credit::{
        self, Chain, ChainMut, ChainRef, Items, Key, Retiring,
        sealed::entries::{
            Gate, Header, Index, Member, Row,
            groups::Receipt,
            issues::{Installed, Route, ordinal},
        },
    },
};

use crate::{
    depot::queue::{links, pool::fair::credit::sealed::payload::keys::Life},
    mem::slot,
};
use std::marker::PhantomData;

type Entry<K, S, D> = Member<Record<K, S, D>>;
type Owner<'d, P, K, S, D, H, I> = Installed<'d, P, Record<K, S, D>, H, I>;
type Parts<'a, S, D, Q> = (&'a mut S, &'a mut D, Q);
type Split<'a, 'p, 'd, K, S, D, H, Q> = (Bound<'a, 'p, 'd, K, H>, &'a mut S, &'a mut D, Q);
type Writable<'a, 'p, 'd, V, A, H, const ONE: bool> =
    Option<ChainMut<'a, 'p, 'd, V, A, H, ONE, true>>;
type Done<'a, S, D, Q> = Result<Parts<'a, S, D, Q>, &'a mut S>;
type Released<'p, 'd, P, K, S, D, H, I> = Option<Route<'p, 'd, P, Record<K, S, D>, H, I>>;

pub struct Record<K, S, D> {
    pub(super) tag: Option<K>,
    state: S,
    data: D,
    queue: Chain,
    peer: Option<Index>,
}

impl<K, S, D> Record<K, S, D> {
    pub fn new(tag: K, state: S, data: D) -> Self {
        Self {
            tag: Some(tag),
            state,
            data,
            queue: Chain::default(),
            peer: None,
        }
    }

    pub(super) fn with_peer(mut self, terminal: Index) -> Self {
        self.peer = Some(terminal);
        self
    }

    unsafe fn loan<'a, 'p, 'd, V, A, H, const ONE: bool, const OPEN: bool, const DONE: bool>(
        &'a mut self,
        items: &'p Items<V, A, ONE>,
        key: Key<'p, Header<'d, H>>,
    ) -> Parts<'a, S, D, ChainMut<'a, 'p, 'd, V, A, H, ONE, OPEN, DONE>> {
        let queue = unsafe { ChainMut::new(items, &mut self.queue, key) };
        (&mut self.state, &mut self.data, queue)
    }
}

#[repr(transparent)]
pub struct Cutoff<'d, P>(Option<key::Handle<(&'d (), P)>>);

impl<P> Copy for Cutoff<'_, P> {}

impl<P> Clone for Cutoff<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Default for Cutoff<'_, P> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<P> PartialEq for Cutoff<'_, P> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<P> Eq for Cutoff<'_, P> {}

impl<'d, P> Cutoff<'d, P> {
    pub const EMPTY: Self = Self(None);

    pub const fn is_empty(self) -> bool {
        self.0.is_none()
    }

    fn new(key: key::Handle) -> Self {
        Self(Some(key::Handle::from_parts(key.parts())))
    }

    pub fn live<K, S, D, H, I>(self, owner: &Owner<'d, P, K, S, D, H, I>, _: &Gate<'d, 0>) -> Self {
        let Some(end) = self.0 else {
            return self;
        };
        let key = key::Handle::from_parts(end.parts());
        let proof = unsafe { depot::raw::Proof::physical(&owner.slots, key) };
        let Ok(position) = slab::raw::Position::try_from(proof) else {
            return Self::EMPTY;
        };
        let entry: *mut Entry<K, S, D> = position.into();
        if unsafe { (*entry).value.tag.is_some() } {
            self
        } else {
            Self::EMPTY
        }
    }
}

const _: () = assert!(size_of::<Cutoff<'static, ()>>() == 2 * size_of::<u32>());

pub struct Ordered<'a, 'p, 'd, P, K, S, D, H, I> {
    owner: &'p Owner<'d, P, K, S, D, H, I>,
    row: &'a Row<H>,
    entry: &'a mut Entry<K, S, D>,
    head: key::Handle,
}

impl<'p, 'd, P, K, S, D, H, I> Route<'p, 'd, P, Record<K, S, D>, H, I> {
    pub fn depth(&self, _: &Gate<'d, 0>) -> capacity::Count {
        self.lane().row().depth.get()
    }

    pub fn cutoff(&self, _: &Gate<'d, 0>) -> Cutoff<'d, P> {
        self.lane()
            .row()
            .ends
            .back()
            .map_or(Cutoff::EMPTY, Cutoff::new)
    }

    pub fn live_cutoff(&self, end: Cutoff<'d, P>, gate: &Gate<'d, 0>) -> Cutoff<'d, P> {
        let live = end.live(self.owner, gate);
        if let Some(key) = live.0 {
            let index = unsafe { ordinal(key::Handle::from_parts(key.parts())) };
            if unsafe { self.owner.key(index) }.lane() != self.index() {
                return Cutoff::EMPTY;
            }
        }
        live
    }

    pub fn front_tag<'a>(&self, _: &'a Gate<'d, 0>) -> Option<&'a K>
    where
        'p: 'a,
    {
        let head = self.lane().row().ends.head()?;
        unsafe { (*self.owner.member(ordinal(head))).value.tag.as_ref() }
    }

    pub fn front<'a>(&self, _: &'a mut Gate<'d, 0>) -> Option<Ordered<'a, 'p, 'd, P, K, S, D, H, I>>
    where
        'p: 'a,
    {
        let row = self.lane().row();
        let head = row.ends.head()?;
        Some(Ordered {
            owner: self.owner,
            row,
            entry: unsafe { &mut *self.owner.member(ordinal(head)) },
            head,
        })
    }
}

type Popped<'p, 'd, K, H> = (
    capacity::Count,
    Option<K>,
    Option<Retiring<'p, Header<'d, H>>>,
);

pub struct Bound<'a, 'p, 'd, K, H> {
    row: &'a Row<H>,
    tag: &'a mut Option<K>,
    next: Option<key::Handle>,
    parked: Option<Retiring<'p, Header<'d, H>>>,
}

impl<'p, 'd, K, H> Bound<'_, 'p, 'd, K, H> {
    pub fn pop(self) -> Popped<'p, 'd, K, H> {
        let depth = unsafe { self.row.advance(self.next) };
        (depth, self.tag.take(), self.parked)
    }
}

impl<'a, 'p, 'd, P, K, S, D, H, I> Ordered<'a, 'p, 'd, P, K, S, D, H, I> {
    pub fn tag(&self) -> Option<&K> {
        self.entry.value.tag.as_ref()
    }

    pub fn terminal_tag(&self) -> Option<&K> {
        let peer = self.entry.value.peer?;
        unsafe { (*self.owner.member(peer)).value.tag.as_ref() }
    }

    pub fn cutoff(&self) -> Cutoff<'d, P> {
        Cutoff::new(self.head)
    }

    pub fn state(&self) -> &S {
        &self.entry.value.state
    }

    pub fn data(&self) -> &D {
        &self.entry.value.data
    }
}

impl<'a, 'p, 'd, P, K, S, D, H, V, A, const ONE: bool>
    Ordered<'a, 'p, 'd, P, K, S, D, H, Items<V, A, ONE>>
{
    pub fn parts(&mut self) -> Option<Parts<'_, S, D, ChainMut<'_, 'p, 'd, V, A, H, ONE, true>>> {
        let key = unsafe { self.owner.key(ordinal(self.head)) };
        if !key.life().is_writable() {
            return None;
        }
        Some(unsafe { self.entry.value.loan(&self.owner.items, key) })
    }

    pub fn split(self) -> Split<'a, 'p, 'd, K, S, D, H, Writable<'a, 'p, 'd, V, A, H, ONE>> {
        let index = unsafe { ordinal(self.head) };
        let debt = Retiring::new(unsafe {
            depot::raw::Proof::initialized((&self.owner.residents, index))
        });
        let key = debt.key();
        let life = key.life();
        let value = &mut self.entry.value;
        let bound = Bound {
            row: self.row,
            tag: &mut value.tag,
            next: self.entry.next,
            parked: matches!(life, Life::Parked).then_some(debt),
        };
        let open = life
            .is_writable()
            .then(|| unsafe { ChainMut::new(&self.owner.items, &mut value.queue, key) });
        (bound, &mut value.state, &mut value.data, open)
    }
}

impl<'p, 'd, P, K, S, D, H, I> Receipt<'p, 'd, P, Record<K, S, D>, H, 0, I> {
    pub fn tag_mut<'a>(&'a mut self, _: &'a mut Gate<'d, 0>) -> Option<&'a mut K> {
        unsafe { (*self.owner.member(self.terminal)).value.tag.as_mut() }
    }

    pub fn is_linked(&self, _: &Gate<'d, 0>) -> bool {
        unsafe { (*self.owner.member(self.terminal)).value.tag.is_some() }
    }
}
pub struct Finished<R>(R);

impl<R> Finished<R> {
    pub fn into_inner(self) -> R {
        self.0
    }
}

impl<'p, 'd, P, K, S, D, H, I> Receipt<'p, 'd, P, Record<K, S, D>, H, 0, I> {
    pub fn finish<'a>(
        terminal: slot::Occupied<'_, Self, (), slot::Tagged>,
        gate: &'a mut Gate<'d>,
    ) -> Result<Finished<Self>, &'a mut S>
    where
        'p: 'a,
    {
        terminal.get().unlinked(gate)?;
        Ok(Finished(terminal.take().0))
    }

    fn unlinked<'a>(&self, _: &'a mut Gate<'d>) -> Result<&'a mut Record<K, S, D>, &'a mut S>
    where
        'p: 'a,
    {
        let record = unsafe { &mut (*self.owner.member(self.terminal)).value };
        if record.tag.is_some() {
            return Err(&mut record.state);
        }
        Ok(record)
    }

    fn detached(&self) -> Retiring<'p, Header<'d, H>> {
        Retiring::new(unsafe {
            depot::raw::Proof::initialized((&self.owner.residents, self.terminal))
        })
    }

    pub fn defer(self) {
        self.detached().defer();
    }

    pub fn retire<'a>(self, gate: &'a mut Gate<'d, 0>) -> Settling<'a, 'p, 'd, P, K, S, D, H, I>
    where
        'p: 'a,
    {
        Settling::new(self.owner, gate, self.detached())
    }
}

impl<'p, 'd, P, K, S, D, H, V, A, const N: usize, const ONE: bool>
    Receipt<'p, 'd, P, Record<K, S, D>, H, N, Items<V, A, ONE>>
{
    pub fn observe<'a>(
        &self,
        _: &'a mut Gate<'d, 0>,
    ) -> Parts<'a, S, D, ChainMut<'a, 'p, 'd, V, A, H, ONE>>
    where
        'p: 'a,
    {
        unsafe { self.loan() }
    }

    unsafe fn loan<'a, const DONE: bool>(
        &self,
    ) -> Parts<'a, S, D, ChainMut<'a, 'p, 'd, V, A, H, ONE, false, DONE>>
    where
        'p: 'a,
    {
        unsafe {
            let entry = self.owner.member(self.terminal);
            (*entry)
                .value
                .loan(&self.owner.items, self.owner.key(self.terminal))
        }
    }
}

impl<'p, 'd, P, K, S, D, H, V, A, const ONE: bool>
    Receipt<'p, 'd, P, Record<K, S, D>, H, 0, Items<V, A, ONE>>
{
    pub fn try_done<'a>(
        &self,
        gate: &'a mut Gate<'d>,
    ) -> Done<'a, S, D, ChainMut<'a, 'p, 'd, V, A, H, ONE, false, true>>
    where
        'p: 'a,
    {
        let record = self.unlinked(gate)?;
        Ok(unsafe { record.loan(&self.owner.items, self.owner.key(self.terminal)) })
    }
}

impl<'p, 'd, P, K, S, D, H, V, A, const ONE: bool>
    Finished<Receipt<'p, 'd, P, Record<K, S, D>, H, 0, Items<V, A, ONE>>>
{
    pub fn observe(&mut self) -> Parts<'_, S, D, ChainMut<'_, 'p, 'd, V, A, H, ONE, false, true>> {
        unsafe { self.0.loan() }
    }

    pub fn view(&self) -> ChainRef<'_, V, A, ONE> {
        unsafe {
            let entry = self.0.owner.member(self.0.terminal);
            ChainRef::new(&self.0.owner.items, &(*entry).value.queue)
        }
    }
}

#[must_use]
pub struct Settling<'a, 'p, 'd, P, K, S, D, H, I> {
    owner: &'p Owner<'d, P, K, S, D, H, I>,
    record: *mut Record<K, S, D>,
    gate: PhantomData<&'a mut Gate<'d, 0>>,
    debt: Retiring<'p, Header<'d, H>>,
}

impl<'p, 'd, P, K, S, D, H, I> Settling<'_, 'p, 'd, P, K, S, D, H, I> {
    pub fn route(&self) -> Route<'p, 'd, P, Record<K, S, D>, H, I> {
        Route {
            owner: self.owner,
            index: self.debt.key().lane(),
        }
    }

    pub fn defer(self) {
        self.debt.defer();
    }

    pub fn complete(self) -> Released<'p, 'd, P, K, S, D, H, I> {
        let record = unsafe { &*self.record };
        if !record.queue.is_empty() {
            self.defer();
            return None;
        }
        let key = self.debt.key();
        let index = self.debt.index();
        if self.debt.retire().is_break() {
            return None;
        }
        unsafe { release(self.owner, index, key, record.tag.is_some()) }
    }
}

impl<'p, 'd, P, K, S, D, H, V, A, const ONE: bool>
    Settling<'_, 'p, 'd, P, K, S, D, H, Items<V, A, ONE>>
{
    pub fn observe(&mut self) -> Parts<'_, S, D, ChainMut<'_, 'p, 'd, V, A, H, ONE>> {
        unsafe { (*self.record).loan(&self.owner.items, self.debt.key()) }
    }
}

impl<'a, 'p: 'a, 'd, P, K, S, D, H, I> Settling<'a, 'p, 'd, P, K, S, D, H, I> {
    fn new(
        owner: &'p Owner<'d, P, K, S, D, H, I>,
        _: &'a mut Gate<'d, 0>,
        debt: Retiring<'p, Header<'d, H>>,
    ) -> Self {
        Self {
            owner,
            record: unsafe { &raw mut (*owner.member(debt.index())).value },
            gate: PhantomData,
            debt,
        }
    }
}

impl<'d, P, K, S, D, H, I> Installed<'d, P, Record<K, S, D>, H, I> {
    pub fn retiring<'a, 'p: 'a>(
        &'p self,
        gate: &'a mut Gate<'d, 0>,
    ) -> Option<Settling<'a, 'p, 'd, P, K, S, D, H, I>> {
        Some(Settling::new(self, gate, self.residents.pop()?))
    }

    pub fn released(&self, _: &mut Gate<'d, 0>) -> Option<Released<'_, 'd, P, K, S, D, H, I>> {
        let debt = self.residents.pop::<true>()?;
        let index = debt.index();
        let linked = unsafe { (*self.member(index)).value.tag.is_some() };
        Some(unsafe { release(self, index, debt.key(), linked) })
    }
}

unsafe fn release<'p, 'd, P, K, S, D, H, I>(
    owner: &'p Owner<'d, P, K, S, D, H, I>,
    index: Index,
    key: Key<'_, Header<'d, H>>,
    linked: bool,
) -> Released<'p, 'd, P, K, S, D, H, I> {
    if linked {
        key.park();
        return None;
    }
    let lane = key.lane();
    unsafe { owner.retire(index, lane) };
    Some(Route { owner, index: lane })
}

impl<P, K, S, D, H, I> Installed<'_, P, credit::Record<K, S, D>, H, I> {
    pub fn pop_tag(&mut self, next: &mut u32) -> Option<K> {
        for index in links::Index::positions(*next..self.capacity().get()) {
            let row = Route { owner: self, index }.lane().row();
            if let Some(head) = row.ends.head() {
                let entry = unsafe { &mut *self.member(ordinal(head)) };
                unsafe { row.advance(entry.next) };
                return entry.value.tag.take();
            }
            *next += 1;
        }
        None
    }
}
