use crate::{
    alloc,
    base::cell::region,
    depot::{
        self,
        arena::linked::{self, fifo::ends},
        queue::{
            links,
            pool::fair::credit::{
                Header, Key, Payloads, Payment, Refusal,
                sealed::payload::{
                    Item, Live, Wait,
                    holds::{Claim, Detached, Split},
                    subtract,
                },
            },
        },
    },
    mem::{self, credit::fair, lease, rc, slot},
};
use std::{marker::PhantomData, mem::take};

type Arena<D, A> = depot::raw::Arena<Item<D, A>, (), false>;
type Owner<'s, 'd, H> = Key<'s, Header<'d, H>>;

pub trait Axis: mem::raw::Amount<2, usize> {
    const AXIS: usize = 1;
}

impl Axis for [usize; 2] {
    const AXIS: usize = 0;
}

impl Axis for fair::Bytes {}
impl Axis for fair::Counted {}

pub trait Packed: Axis {}
pub trait Positive: Packed {}

impl<A: Axis> Packed for A {}
impl Positive for fair::Bytes {}
impl Positive for fair::Counted {}

pub struct Items<D, A, const ONE: bool>(Arena<D, A>);

impl<D, A: Packed, const ONE: bool> Items<D, A, ONE> {
    pub(in crate::depot::queue::pool::fair::credit) fn try_new(
        payloads: &Payloads,
        entries: usize,
        lanes: usize,
    ) -> Result<Self, alloc::Error> {
        let capacity = if ONE {
            if payloads.limit[0] > 1 {
                return Err(alloc::Error::Overflow);
            }
            entries
        } else {
            payloads.reserve[A::AXIS]
                .checked_mul(lanes)
                .and_then(|local| local.checked_add(payloads.shared.get()[A::AXIS]))
                .ok_or(alloc::Error::Overflow)?
        };
        Ok(Self(Arena::try_new(capacity)?))
    }
}

pub struct Chain {
    ends: ends::Exclusive<linked::raw::Index>,
    sum: [usize; 3],
    extra: [usize; 2],
}

impl Default for Chain {
    fn default() -> Self {
        Self {
            ends: ends::Exclusive::empty(),
            sum: [0; 3],
            extra: [0; 2],
        }
    }
}

impl Chain {
    pub fn queued(&self) -> [usize; 3] {
        self.sum
    }

    pub fn is_empty(&self) -> bool {
        self.sum == [0; 3]
    }
}

pub struct ChainRef<'a, D, A, const ONE: bool> {
    items: &'a Items<D, A, ONE>,
    queue: &'a Chain,
}

impl<'a, D, A, const ONE: bool> ChainRef<'a, D, A, ONE> {
    pub(in crate::depot::queue::pool::fair::credit) unsafe fn new(
        items: &'a Items<D, A, ONE>,
        queue: &'a Chain,
    ) -> Self {
        Self { items, queue }
    }

    pub fn queued(&self) -> [usize; 3] {
        self.queue.queued()
    }

    pub fn iter(self) -> impl Iterator<Item = &'a D> {
        let source = unsafe { depot::raw::Proof::same(&self.items.0, &self.queue.ends) };
        Arena::fifo_iter(source).map(|item| &item.0)
    }
}

pub struct ChainMut<
    'a,
    's,
    'd,
    D,
    A,
    H,
    const ONE: bool,
    const OPEN: bool = false,
    const DONE: bool = false,
> {
    items: &'s Items<D, A, ONE>,
    queue: &'a mut Chain,
    key: Owner<'s, 'd, H>,
}

impl<'a, 's, 'd, D, A, H, const ONE: bool, const OPEN: bool, const DONE: bool>
    ChainMut<'a, 's, 'd, D, A, H, ONE, OPEN, DONE>
{
    pub(in crate::depot::queue::pool::fair::credit) unsafe fn new(
        items: &'s Items<D, A, ONE>,
        queue: &'a mut Chain,
        key: Owner<'s, 'd, H>,
    ) -> Self {
        const { assert!(!OPEN || !DONE) }
        Self { items, queue, key }
    }

    pub fn queued(&self) -> [usize; 3] {
        self.queue.queued()
    }

    pub fn cancel_wait(&self) -> Option<&'s H> {
        let (_, account, target) = self.key.balance();
        account.cancel(self.key.index().get(), target)
    }

    pub fn into_front(self) -> Result<Front<'a, 's, 'd, D, A, H, ONE, DONE>, Self> {
        let Some(index) = self.queue.ends.head() else {
            return Err(self);
        };
        let item =
            unsafe { depot::raw::Front::new(&self.items.0.inner, &mut self.queue.ends, index) };
        Ok(Front {
            item,
            sum: &mut self.queue.sum,
            key: self.key,
        })
    }

    pub fn front(self) -> Option<Front<'a, 's, 'd, D, A, H, ONE, DONE>> {
        self.into_front().ok()
    }

    pub fn refund(&mut self)
    where
        &'s H: mem::Return<Item = ()>,
    {
        let amount = fair::Value::saved(take(&mut self.queue.extra));
        subtract(&mut self.queue.sum, amount);
        self.key.refund::<false>(amount);
    }

    pub fn refund_count(&mut self) -> Option<[usize; 3]>
    where
        &'s H: mem::Return<Item = ()>,
    {
        if !self.queue.ends.is_empty() {
            return None;
        }
        self.queue.extra = [0; 2];
        let all = take(&mut self.queue.sum);
        self.key.refund::<false>(all);
        Some(all)
    }
}

impl<'a, 's, 'd, D, A, H, const ONE: bool> ChainMut<'a, 's, 'd, D, A, H, ONE, true> {
    fn acquire<T: mem::raw::Amount<3, usize>>(
        &mut self,
        amount: T,
        local: bool,
        shared: bool,
    ) -> Result<(), Refusal> {
        let header = self.key.header();
        let lane = self.key.lane();
        let (pool, account, target) = unsafe { header.balance(lane) };
        let index = self.key.index().get();
        let result = pool.charge(account, &mut self.queue.sum, amount, local);
        match result {
            Err(Refusal::Backpressure { .. }) => account.waiting.set(Some(Wait::Local(index))),
            Err(Refusal::Credit(fair::Cause::Exhausted {
                axis,
                required,
                available: spare,
            })) if shared => {
                let add = amount.get();
                account.waiting.set(Some(Wait::Credit(index, add)));
                let _ = account.arm(header, pool, lane.raw(), add, Some(axis));
                return Err(Refusal::Backpressure {
                    axis,
                    required,
                    available: spare,
                });
            }
            _ => {
                account.cancel(index, target);
            }
        }
        result
    }

    pub fn try_charge(
        mut self,
        amount: fair::Value<[usize; 2], false>,
        local: bool,
        shared: bool,
    ) -> Result<(), Refusal> {
        self.acquire(amount, local, shared)?;
        let [_, values, bytes] = mem::raw::Amount::get(amount);
        self.queue.extra[0] += values;
        self.queue.extra[1] += bytes;
        Ok(())
    }

    pub fn try_vacant(
        mut self,
        amount: fair::Value<A>,
        local: bool,
        shared: bool,
    ) -> Result<Vacant<'a, 's, 'd, D, A, H>, Refusal>
    where
        A: Packed,
        &'s H: mem::Return<Item = ()>,
    {
        self.acquire(amount, local, shared)?;
        Ok(Vacant {
            items: &self.items.0,
            debit: mem::Lease::open(Rollback(self.queue, self.key, PhantomData), amount),
        })
    }
}

impl<D, A, H> ChainMut<'_, '_, '_, D, A, H, true, true> {
    pub fn try_count(mut self, amount: fair::Value<fair::Counted>) -> Result<(), Refusal> {
        self.acquire(amount, true, true)
    }
}

struct Rollback<'a, 's, 'd, H, A>(&'a mut Chain, Owner<'s, 'd, H>, PhantomData<A>);

impl<'s, H, A: Packed> mem::Return for Rollback<'_, 's, '_, H, A>
where
    &'s H: mem::Return<Item = ()>,
{
    type Item = fair::Value<A>;

    fn return_item(self, amount: Self::Item) {
        subtract(&mut self.0.sum, amount);
        self.1.refund::<true>(amount);
    }
}

pub struct Vacant<'a, 's, 'd, D, A: Packed, H>
where
    &'s H: mem::Return<Item = ()>,
{
    items: &'s Arena<D, A>,
    debit: mem::Lease<Rollback<'a, 's, 'd, H, A>, lease::Open>,
}

type Placed<'p, T> =
    slot::Occupied<'p, T, region::Identity<'p>, slot::Bare, slot::raw::Guard<'p, T>>;

impl<'s, D, A: Packed, H> Vacant<'_, 's, '_, D, A, H>
where
    &'s H: mem::Return<Item = ()>,
{
    pub fn try_insert<E>(
        self,
        write: impl for<'p> FnOnce(
            slot::Vacant<'p, D, region::Identity<'p>>,
        ) -> Result<Placed<'p, D>, E>,
    ) -> Result<(), E> {
        let entry = unsafe { self.items.reserve() };
        let live = entry.try_insert(*self.debit.item(), write)?;
        let (owner, _) = self.debit.into_parts();
        linked::raw::Live::append_ends(unsafe {
            depot::raw::Proof::append(live, &mut owner.0.ends)
        });
        Ok(())
    }
}

pub struct Front<'a, 's, 'd, D, A, H, const ONE: bool, const DONE: bool = false> {
    item: depot::raw::Front<'a, 's, Item<D, A>, false>,
    sum: &'a mut [usize; 3],
    key: Owner<'s, 'd, H>,
}

impl<'s, 'd, D, A: Packed, H, const ONE: bool, const DONE: bool>
    Front<'_, 's, 'd, D, A, H, ONE, DONE>
where
    &'s H: mem::Return<Item = ()>,
{
    pub fn get(&self) -> &D {
        &self.item.get().0
    }

    pub fn amount(&self) -> fair::Value<A> {
        self.item.get().1
    }

    pub fn pop<const WAKE: bool>(self) -> D {
        let (value, amount) = self.item.pop();
        subtract(self.sum, amount);
        self.key.refund::<WAKE>(amount);
        value
    }

    pub fn discard(self) -> usize {
        let amount = self.amount();
        self.item.discard();
        subtract(self.sum, amount);
        self.key.refund::<false>(amount);
        self.sum[0]
    }

    fn payment(&self) -> Payment<'s, Header<'d, H>, links::Index, A, ONE> {
        const { assert!(!ONE || DONE) }
        Payment::new(unsafe { depot::raw::Proof::initialized((self.key, self.amount())) })
    }

    fn take<const WAKE: bool>(self, amount: fair::Value<A>) -> Live<'s, D, A> {
        let value = self.item.detach();
        subtract(self.sum, amount);
        self.key.refund::<WAKE>(fair::Data);
        value
    }

    fn split(self) -> Result<(Live<'s, D, A>, Split<'s, 'd, H>), rc::Error> {
        let payment = self.payment();
        let amount = payment.amount();
        let (_, parts) = payment.try_split()?;
        Ok((self.take::<false>(amount), Split::new(parts)))
    }

    pub fn try_hold(self) -> Result<Detached<'s, D, A, Split<'s, 'd, H>>, rc::Error>
    where
        A: Positive,
    {
        let (value, claim) = self.split()?;
        Ok(Detached { value, claim })
    }

    pub fn try_place<'p, B>(
        self,
        place: slot::Vacant<'p, linked::raw::Retained<D, Split<'s, 'd, H>>, B>,
    ) -> Result<slot::Occupied<'p, linked::raw::Retained<D, Split<'s, 'd, H>>, B>, rc::Error> {
        let (value, claim) = self.split()?;
        Ok(value.take_into(place, claim))
    }
}

impl<'s, 'd, D, A: Positive, H, const DONE: bool> Front<'_, 's, 'd, D, A, H, false, DONE>
where
    &'s H: mem::Return<Item = ()>,
{
    pub fn try_node<const WAKE: bool>(
        self,
    ) -> Result<Detached<'s, D, A, Claim<'s, 'd, H, A>>, rc::Error> {
        let payment = self.payment();
        let amount = payment.amount();
        let loan = payment.try_lease()?;
        Ok(Detached {
            value: self.take::<WAKE>(amount),
            claim: Claim::new(loan),
        })
    }
}

impl<'s, D, A: Packed, H, const ONE: bool, const DONE: bool> mem::Return
    for Front<'_, 's, '_, D, A, H, ONE, DONE>
where
    &'s H: mem::Return<Item = ()>,
{
    type Item = ();

    fn return_item(self, (): ()) {
        self.discard();
    }
}
