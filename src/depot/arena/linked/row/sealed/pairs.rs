use std::num::NonZero;

use crate::depot::arena::linked::row::sealed::{
    Cells, Ends, Index, Lane, Token, owners::Reservation, places::One,
};
use crate::depot::queue::pool::fair::credit::Book;

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct Charge<const PREFIX: usize>(NonZero<u32>);

impl<const PREFIX: usize> Charge<PREFIX> {
    pub const fn try_new(body: usize) -> Option<Self> {
        if PREFIX == 0 || PREFIX > u32::MAX as usize || body > u32::MAX as usize - PREFIX {
            return None;
        }
        match NonZero::new((PREFIX + body) as u32) {
            Some(total) => Some(Self(total)),
            None => None,
        }
    }

    pub const fn total(self) -> NonZero<u32> {
        self.0
    }

    pub const fn body(self) -> u32 {
        self.0.get() - PREFIX as u32
    }
}

struct First {
    index: Index,
    resident: u32,
}

pub struct Pair<'s, 'd, T, K, L: Copy, B, C> {
    first: First,
    last: One<'s, 'd, T, K, L, B, C>,
}

type Parts<O> = (O, O);

impl First {
    fn bind<'s, 'd, T, K, L: Copy, B, C>(
        self,
        lane: Lane<'s, 'd, T, K, L, B, C>,
    ) -> One<'s, 'd, T, K, L, B, C> {
        One {
            lane,
            index: self.index,
            resident: self.resident,
        }
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Pair<'s, 'd, T, K, L, B, C> {
    pub(super) fn new<const PREFIX: usize>(
        lane: Lane<'s, 'd, T, K, L, B, C>,
        first: Index,
        second: Index,
        charge: Charge<PREFIX>,
    ) -> Self {
        Self {
            first: First {
                index: first,
                resident: PREFIX as u32,
            },
            last: One {
                lane,
                index: second,
                resident: charge.body(),
            },
        }
    }

    pub fn split(self) -> Parts<One<'s, 'd, T, K, L, B, C>> {
        (self.first.bind(self.last.lane), self.last)
    }

    fn release(self, cells: &mut Cells<'d>) -> *mut (T, K) {
        let lane = self.last.lane;
        let rows = &lane.slab.rows;
        let last = rows.cell(cells, self.last.index);
        rows.recycle(last, self.last.index);
        let value = last.value.as_mut_ptr();
        rows.recycle(rows.cell(cells, self.first.index), self.first.index);
        lane.account()
            .refund::<true>(cells, [2, self.first.resident + self.last.resident]);
        value
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Reservation<'d>
    for Pair<'s, 'd, T, K, L, B, C>
{
    type Single = One<'s, 'd, T, K, L, B, C>;

    fn prefix(self, token: &mut Token<'d>) -> Self::Single {
        let (first, last) = self.split();
        last.rollback(token);
        first
    }

    fn rollback(self, token: &mut Token<'d>) {
        self.release(Cells::from_token(token));
    }
}

use std::mem::MaybeUninit;

use crate::{
    base::Either,
    depot::arena::linked::row::sealed::places::Reduced,
    mem::{self, lease, slot},
};

pub struct Item<H, T, K: Copy> {
    source: Either<H, T>,
    tag: MaybeUninit<K>,
}

type Branch<'p, H, T, K> = Either<slot::Occupied<'p, H>, (slot::Occupied<'p, T>, K)>;

impl<H, T, K: Copy> Item<H, T, K> {
    pub fn new(body: T, tag: K) -> Self {
        Self {
            source: Either::Right(body),
            tag: MaybeUninit::new(tag),
        }
    }

    pub fn header(header: H) -> Self {
        Self {
            source: Either::Left(header),
            tag: MaybeUninit::uninit(),
        }
    }

    pub fn source(&self) -> &Either<H, T> {
        &self.source
    }

    pub fn split(item: slot::Occupied<'_, Self>) -> Branch<'_, H, T, K> {
        let item = item.detach();
        let source = unsafe { slot::raw::Guard::occupied(&raw mut item.source) };
        match source.into_either() {
            Either::Left(first) => Either::Left(first),
            Either::Right(last) => Either::Right((last, unsafe { item.tag.assume_init() })),
        }
    }
}

type Unit = MaybeUninit<()>;
type Single<'s, 'd, H, T, K, L, B, C> = One<'s, 'd, Item<H, T, K>, Unit, L, B, C>;
type Both<'s, 'd, H, T, K, L, B, C> = Pair<'s, 'd, Item<H, T, K>, Unit, L, B, C>;

struct Stored<O>(O);

impl<'s, 'd, T, K, L: Copy, B, C> Stored<One<'s, 'd, T, K, L, B, C>> {
    fn clear(self) -> One<'s, 'd, T, K, L, B, C> {
        let one = self.0;
        let node = one.lane.slab.rows.ptr(one.index);
        unsafe { (*node).value.assume_init_drop() };
        one
    }
}

impl<T, K, L: Copy, B, C> mem::Return for Stored<One<'_, '_, T, K, L, B, C>> {
    type Item = ();

    fn return_item(self, (): ()) {
        self.clear();
    }
}

type Guard<O> = mem::Lease<Stored<O>, lease::Open>;

pub struct Active<'s, 'd, H, T, K: Copy, L: Copy, B, C> {
    lease: Guard<Single<'s, 'd, H, T, K, L, B, C>>,
    actual: u32,
}

pub struct Pending<'s, 'd, H, T, K: Copy, L: Copy, B, C> {
    first: First,
    lease: Guard<Single<'s, 'd, H, T, K, L, B, C>>,
}

impl<'s, 'd, H, T, K: Copy, L: Copy, B, C> Both<'s, 'd, H, T, K, L, B, C> {
    pub fn stage_body(self, body: T) -> Pending<'s, 'd, H, T, K, L, B, C> {
        let node = self.last.lane.slab.rows.ptr(self.last.index);
        let item = Item {
            source: Either::Right(body),
            tag: MaybeUninit::uninit(),
        };
        unsafe { (*node).value.write((item, Unit::new(()))) };
        Pending {
            first: self.first,
            lease: mem::Lease::open(Stored(self.last), ()),
        }
    }
}

impl<'s, 'd, H, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Pending<'s, 'd, H, T, K, L, B, C> {
    pub fn get(&self) -> &Either<H, T> {
        let one = &self.lease.sink().0;
        let node = one.lane.slab.rows.ptr(one.index);
        unsafe { (*node).value.assume_init_ref().0.source() }
    }

    pub fn clear(self) -> Both<'s, 'd, H, T, K, L, B, C> {
        Pair {
            first: self.first,
            last: self.lease.into_parts().0.clear(),
        }
    }

    pub fn reject<'t>(self, token: &'t mut Token<'d>) -> slot::Occupied<'t, Either<H, T>>
    where
        's: 't,
    {
        let (Stored(last), ()) = self.lease.into_parts();
        let pair = Pair {
            first: self.first,
            last,
        };
        let value = pair.release(Cells::from_token(token));
        unsafe { slot::raw::Guard::occupied(&raw mut (*value).0.source) }
    }

    pub fn try_admit(self, actual: usize) -> Result<Reduced<Self>, Self> {
        Reduced::try_new(self.lease.sink().0.resident, self, actual)
    }
}

type Split<'s, 'd, H, T, K, L, B, C> = (
    Single<'s, 'd, H, T, K, L, B, C>,
    Active<'s, 'd, H, T, K, L, B, C>,
);

impl<'s, 'd, H, T, K: Copy, L: Copy, B, C> Reduced<Pending<'s, 'd, H, T, K, L, B, C>> {
    pub fn split(self) -> Split<'s, 'd, H, T, K, L, B, C> {
        let Pending { first, lease } = self.owner;
        let actual = self.actual;
        (first.bind(lease.sink().0.lane), Active { lease, actual })
    }
}

impl<'d, H, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Active<'_, 'd, H, T, K, L, B, C> {
    pub fn commit(self, token: &mut Token<'d>, wire: L, tag: K) {
        let (Stored(owner), ()) = self.lease.into_parts();
        let one = Reduced {
            owner,
            actual: self.actual,
        }
        .settle(token);
        let node = one.lane.slab.rows.cell(Cells::from_token(token), one.index);
        unsafe { node.value.assume_init_mut() }.0.tag.write(tag);
        one.ready(node, wire).append(token);
    }
}
