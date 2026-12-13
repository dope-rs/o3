use crate::depot::queue::pool::fair::credit::Key;
use crate::{
    depot::{
        self,
        arena::{
            linked::fifo::ends,
            slab::{self, key},
        },
        capacity,
        queue::{
            links,
            pool::fair::credit::sealed::entries::{
                Denied, Gate, Index, Issuer, Member, Oversized, Vacancy,
                issues::{Installed, Route, ordinal},
                orders::Record,
            },
        },
    },
    mem::{self, lease, slot},
};
use std::{array, mem::MaybeUninit, num::NonZero};

#[derive(Clone, Copy)]
pub(super) struct Group<const N: usize>(());

impl<const N: usize> Group<N> {
    pub(super) const VALUE: Self = {
        assert!(N < usize::MAX);
        Self(())
    };

    pub(super) const fn get(&self) -> usize {
        N + 1
    }

    pub(super) fn admit(entries: usize, lanes: usize) -> Result<Self, Oversized> {
        if N != 0 {
            let capacity = entries - lanes + 1;
            if N >= capacity {
                return Err(Oversized {
                    requested: NonZero::<usize>::MIN.saturating_add(N),
                    capacity,
                });
            }
        }
        Ok(Self::VALUE)
    }
}

struct Owner<'g, 'p, 'd, P, T, H, const N: usize, I> {
    installed: &'p Installed<'d, P, T, H, I>,
    _issue: Issuer<'g, 'd>,
    amount: Group<N>,
}

impl<'p, P, T, H, const N: usize, I> mem::Return for Owner<'_, 'p, '_, P, T, H, N, I> {
    type Item = (links::Index, slab::raw::Detached<Vacancy<'p, T>>);

    fn return_item(self, (index, terminal): Self::Item) {
        drop(unsafe { terminal.attach(&self.installed.slots) });
        Route {
            owner: self.installed,
            index,
        }
        .lane()
        .refund(self.amount);
    }
}

pub struct Grant<'g, 'p, 'd, P, T, H, const N: usize, I = ()>(
    mem::Lease<Owner<'g, 'p, 'd, P, T, H, N, I>, lease::Open>,
);

impl<'g, 'p, 'd, P, T, H, const N: usize, I> Grant<'g, 'p, 'd, P, T, H, N, I> {
    pub(super) fn reserve(
        route: Route<'p, 'd, P, T, H, I>,
        issue: Issuer<'g, 'd>,
        amount: Group<N>,
    ) -> Result<Self, Denied> {
        let slots = &route.owner.slots;
        let lane = route.lane();
        let used = lane.accounts.entries.get();
        let terminal = if N == 0 {
            Some(slab::raw::Vacant::try_reserve(slots).map_err(|e| Denied::refusal(slots, e))?)
        } else {
            let limit = slots
                .remaining()
                .get()
                .checked_sub(amount.get())
                .ok_or(Denied::IdentityExhausted)?;
            if used as usize > limit {
                return Err(Denied::refusal(slots, slab::Vacancy::Full));
            }
            None
        };
        lane.try_acquire::<true>(amount.get())
            .map_err(|cause| Denied::Capacity {
                lane: lane.index,
                cause,
            })?;
        lane.enter(used, amount);
        let terminal = terminal.unwrap_or_else(|| unsafe { slab::raw::Vacant::claim(slots) });
        Ok(Self::new(route, issue, amount, terminal))
    }

    pub(super) fn new(
        route: Route<'p, 'd, P, T, H, I>,
        issue: Issuer<'g, 'd>,
        amount: Group<N>,
        terminal: Vacancy<'p, T>,
    ) -> Self {
        let owner = Owner {
            installed: route.owner,
            _issue: issue,
            amount,
        };
        Self(mem::Lease::open(
            owner,
            (route.index, slab::raw::Detached::new(terminal)),
        ))
    }

    pub fn route(&self) -> Route<'p, 'd, P, T, H, I> {
        Route {
            owner: self.0.sink().installed,
            index: self.0.item().0,
        }
    }

    unsafe fn place(
        route: Route<'p, 'd, P, T, H, I>,
        vacant: Vacancy<'p, T>,
        value: T,
        next: Option<key::Handle>,
    ) -> (key::Handle, Index) {
        let handle = vacant.insert(Member { value, next });
        let index = unsafe { ordinal(handle) };
        Key::bind(unsafe {
            depot::raw::Proof::initialized((&route.owner.residents, index, route.index))
        });
        (handle, index)
    }
}

pub struct Receipt<'p, 'd, P, T, H, const N: usize, I = ()> {
    pub(super) owner: &'p Installed<'d, P, T, H, I>,
    pub(super) lane: links::Index,
    pub(super) terminal: Index,
    members: [Index; N],
}

pub struct Cursor<'a, 'p, 'd, P, T, H, const N: usize, I = ()> {
    group: &'a Receipt<'p, 'd, P, T, H, N, I>,
    position: usize,
}

pub struct Current<'a, 'p, 'd, P, T, H, I = ()> {
    position: &'a mut usize,
    receipt: Receipt<'p, 'd, P, T, H, 0, I>,
}

impl<'a, 'p, 'd, P, T, H, const N: usize, I> Cursor<'a, 'p, 'd, P, T, H, N, I> {
    pub fn new(group: slot::Occupied<'a, Receipt<'p, 'd, P, T, H, N, I>>) -> Self {
        Self {
            group: group.detach(),
            position: 0,
        }
    }

    pub fn current(&mut self) -> Option<(usize, Current<'_, 'p, 'd, P, T, H, I>)> {
        let index = match self.group.members.get(self.position) {
            Some(&index) => index,
            None if self.position == N => self.group.terminal,
            None => return None,
        };
        Some((
            self.position,
            Current {
                position: &mut self.position,
                receipt: Receipt::single(self.group.owner, self.group.lane, index),
            },
        ))
    }
}

impl<'p, 'd, P, T, H, I> Current<'_, 'p, 'd, P, T, H, I> {
    pub fn get(&self) -> &Receipt<'p, 'd, P, T, H, 0, I> {
        &self.receipt
    }

    pub fn take(self) -> Receipt<'p, 'd, P, T, H, 0, I> {
        *self.position += 1;
        self.receipt
    }
}

pub struct Members<I, const N: usize>(I);

type Parts<M, const N: usize> = (<M as Iterator>::Item, Members<M, N>);
type Tagged<'a, T> = slot::Occupied<'a, T, (), slot::Tagged>;
type Batch<'p, 'd, P, K, S, D, H, const N: usize, I> = Receipt<'p, 'd, P, Record<K, S, D>, H, N, I>;

impl<I: Iterator, const N: usize> IntoIterator for Members<I, N> {
    type Item = I::Item;
    type IntoIter = I;

    fn into_iter(self) -> I {
        self.0
    }
}

impl<K, const N: usize> From<[K; N]> for Members<array::IntoIter<K, N>, N> {
    fn from(tags: [K; N]) -> Self {
        Self(tags.into_iter())
    }
}

impl<const N: usize> Members<(), N> {
    pub fn indexed<S: Copy, K: From<(S, usize)>>(
        source: S,
    ) -> Members<impl DoubleEndedIterator<Item = K>, N> {
        Members((0..N).map(move |index| K::from((source, index))))
    }
}

impl<M: DoubleEndedIterator, const N: usize> Members<M, N> {
    fn records<S: Default, D: Copy>(
        (Self(tags), data): (Self, D),
    ) -> Members<impl DoubleEndedIterator<Item = Record<M::Item, S, D>>, N> {
        Members(tags.map(move |tag| Record::new(tag, S::default(), data)))
    }
}

pub struct Pending<'p, 'd, P, T, H, const N: usize, I = ()> {
    terminal: mem::raw::Storage<Receipt<'p, 'd, P, T, H, 0, I>>,
    members: MaybeUninit<[Index; N]>,
}

impl<P, T, H, const N: usize, I> Default for Pending<'_, '_, P, T, H, N, I> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'p, 'd, P, T, H, const N: usize, I> Pending<'p, 'd, P, T, H, N, I> {
    pub const fn new() -> Self {
        Self {
            terminal: mem::raw::Storage::new(()),
            members: MaybeUninit::uninit(),
        }
    }

    pub const fn get(&self) -> Option<&Receipt<'p, 'd, P, T, H, 0, I>> {
        self.terminal.get()
    }

    pub fn split(
        &mut self,
    ) -> Option<Parts<impl ExactSizeIterator<Item = Receipt<'p, 'd, P, T, H, 0, I>> + '_, N>> {
        let (terminal, _) = self.terminal.occupied()?.take();
        // SAFETY: only a complete installation publishes the terminal. Taking
        // it first consumes the sole claim, even if the iterator is forgotten.
        Some(terminal.parts(unsafe { self.members.assume_init_ref() }))
    }
}

impl<'p, 'd, P, T, H, I> From<Receipt<'p, 'd, P, T, H, 0, I>> for Pending<'p, 'd, P, T, H, 0, I> {
    fn from(receipt: Receipt<'p, 'd, P, T, H, 0, I>) -> Self {
        Self {
            terminal: mem::raw::Storage::filled(receipt, ()),
            members: MaybeUninit::new([]),
        }
    }
}

impl<'p, 'd, P, T, H, I> Pending<'p, 'd, P, T, H, 0, I> {
    pub fn occupied(&mut self) -> Option<Tagged<'_, Receipt<'p, 'd, P, T, H, 0, I>>> {
        self.terminal.occupied()
    }
}

impl<'p, 'd, P, T, H, const N: usize, I> Receipt<'p, 'd, P, T, H, N, I> {
    pub const fn route(&self) -> Route<'p, 'd, P, T, H, I> {
        Route {
            owner: self.owner,
            index: self.lane,
        }
    }

    pub fn split<'a>(
        group: slot::Occupied<'a, Self>,
    ) -> Parts<impl ExactSizeIterator<Item = Receipt<'p, 'd, P, T, H, 0, I>> + 'a, N> {
        let group = group.detach();
        Receipt::single(group.owner, group.lane, group.terminal).parts(&group.members)
    }
}

impl<'p, 'd, P, T, H, I> Receipt<'p, 'd, P, T, H, 0, I> {
    fn single(owner: &'p Installed<'d, P, T, H, I>, lane: links::Index, terminal: Index) -> Self {
        Self {
            owner,
            lane,
            terminal,
            members: [],
        }
    }

    pub const fn ordinal(&self) -> u32 {
        self.terminal.get()
    }

    fn parts<'a, const N: usize>(
        self,
        members: &'a [Index; N],
    ) -> Parts<impl ExactSizeIterator<Item = Self> + 'a, N>
    where
        'p: 'a,
    {
        let Self { owner, lane, .. } = self;
        let members = members
            .iter()
            .map(move |&index| Self::single(owner, lane, index));
        (self, Members(members))
    }
}

impl<'p, 'd, P, K, S, D, H, I> Grant<'_, 'p, 'd, P, Record<K, S, D>, H, 0, I> {
    pub fn register(
        self,
        token: &mut Gate<'d, 0>,
        terminal: Record<K, S, D>,
    ) -> Batch<'p, 'd, P, K, S, D, H, 0, I> {
        self.install(token, &mut [], [].into(), terminal)
    }
}

impl<'p, 'd, P, K, S, D, H, const N: usize, I> Grant<'_, 'p, 'd, P, Record<K, S, D>, H, N, I> {
    fn install(
        self,
        _: &mut Gate<'d, 0>,
        indices: &mut [MaybeUninit<Index>; N],
        members: Members<impl DoubleEndedIterator<Item = Record<K, S, D>>, N>,
        terminal: Record<K, S, D>,
    ) -> Batch<'p, 'd, P, K, S, D, H, 0, I> {
        let route = self.route();
        let owner = route.owner;
        let (_, (_, slot)) = self.0.into_parts();
        let vacant = unsafe { slot.attach(&owner.slots) };
        // SAFETY: the reserved slot and lane belong to this same installed owner.
        let (last, terminal) = unsafe { Self::place(route, vacant, terminal, None) };
        let mut first = last;
        for (record, index) in members.0.rev().zip(indices.iter_mut().rev()) {
            // SAFETY: the retained issuer and N+1 charge cover the terminal
            // and exactly N further claims from this slab.
            let vacant = unsafe { slab::raw::Vacant::claim(&owner.slots) };
            let (handle, member) =
                unsafe { Self::place(route, vacant, record.with_peer(terminal), Some(first)) };
            index.write(member);
            first = handle;
        }
        // SAFETY: this gate owns the order and the linked group is complete.
        let row = route.lane().row();
        let ends = &row.ends;
        let tail = ends.back();
        if let Some(previous) = tail {
            unsafe { (*owner.member(ordinal(previous))).next = Some(first) };
        }
        ends::Cell::append(unsafe { depot::raw::Proof::join(ends, Some(first), Some(last), tail) });
        row.depth.set(capacity::Count::new(
            row.depth.get().raw() + Group::<N>::VALUE.get() as u32,
        ));
        Receipt::single(owner, route.index, terminal)
    }
}

impl<'p, 'd, P, K, S: Default, D: Copy, H, const N: usize, I>
    Grant<'_, 'p, 'd, P, Record<K, S, D>, H, N, I>
{
    pub fn publish<'a>(
        self,
        token: &mut Gate<'d, 0>,
        output: &'a mut MaybeUninit<Batch<'p, 'd, P, K, S, D, H, N, I>>,
        members: (Members<impl DoubleEndedIterator<Item = K>, N>, D),
        terminal: Record<K, S, D>,
    ) -> slot::Occupied<'a, Batch<'p, 'd, P, K, S, D, H, N, I>> {
        let place = output.as_mut_ptr();
        // SAFETY: the vacant field has exactly N aligned Index positions.
        let indices = unsafe { &mut *(&raw mut (*place).members).cast() };
        let receipt = self.install(token, indices, Members::records(members), terminal);
        // SAFETY: every private Members constructor yields N elements. The
        // remaining fields are written here before transferring ownership.
        unsafe {
            (&raw mut (*place).owner).write(receipt.owner);
            (&raw mut (*place).lane).write(receipt.lane);
            (&raw mut (*place).terminal).write(receipt.terminal);
            slot::raw::Guard::assume_init(slot::Vacant::new(output))
        }
    }

    pub fn publish_into(
        self,
        token: &mut Gate<'d, 0>,
        output: &mut Pending<'p, 'd, P, Record<K, S, D>, H, N, I>,
        members: (Members<impl DoubleEndedIterator<Item = K>, N>, D),
        terminal: Record<K, S, D>,
    ) {
        output.terminal = mem::raw::Storage::new(());
        // SAFETY: the disjoint member array has N vacant Index positions.
        let indices = unsafe { &mut *output.members.as_mut_ptr().cast() };
        let receipt = self.install(token, indices, Members::records(members), terminal);
        output.terminal.insert(receipt);
    }
}
