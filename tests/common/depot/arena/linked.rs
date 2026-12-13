use std::{cell::Cell, fmt::Debug, marker::PhantomData, rc::Weak};

use o3::depot::{self, arena::linked::fifo::ends};

pub struct RoomAtDrop<'a>(
    pub Weak<depot::raw::Arena<Self>>,
    pub &'a Cell<Option<usize>>,
);

impl Drop for RoomAtDrop<'_> {
    fn drop(&mut self) {
        let room = self.0.upgrade().map(|owner| owner.available());
        assert_eq!(self.1.replace(room), None);
    }
}

pub const NONE: u32 = <u32 as depot::raw::Link>::NONE;

pub struct Slots<'a>(pub &'a [Cell<u32>]);

impl Slots<'_> {
    /// # Safety
    /// `chain` must own only these exact links, and `index` must name a detached slot in them.
    pub unsafe fn push_back(self, chain: &mut ends::Exclusive, index: u32) {
        let tail = chain.back();
        self.0[index as usize].set(NONE);
        if let Some(tail) = tail {
            self.0[tail as usize].set(index);
        }
        unsafe {
            ends::Exclusive::push_back(depot::raw::Proof::insert(chain, index, tail));
        }
    }

    /// # Safety
    /// The front stays current and belongs to these exact links.
    pub unsafe fn advance<'a>(self, front: ends::Front<'a>) -> Option<ends::Front<'a>> {
        let next = self.0[front.get() as usize].replace(NONE);
        ends::Front::advance(unsafe { depot::raw::Proof::detach(front, next) })
    }

    pub fn appended<L: depot::raw::Link<Item = L> + Debug>(first: L, last: L) {
        assert!(first != last && first.item() == Some(first) && last.item() == Some(last));
        let queue = ends::Cell::<L>::empty();
        let links = [Cell::new(L::NONE), Cell::new(L::NONE)];
        let tail = queue.back();
        assert_eq!(tail, None);
        unsafe { ends::Cell::push_back(depot::raw::Proof::insert(&queue, first, tail)) };
        let mut current = queue.front();
        let tail = queue.back();
        assert_eq!(tail, Some(first));
        links[0].set(last);
        unsafe { ends::Cell::push_back(depot::raw::Proof::insert(&queue, last, tail)) };
        assert_eq!(queue.head(), Some(first));
        for (expected, link) in [first, last].into_iter().zip(links) {
            let Some(front) = current else {
                unreachable!("front")
            };
            assert_eq!(front.get(), expected);
            current = ends::Front::advance(unsafe { depot::raw::Proof::detach(front, link.get()) });
        }
        assert!(current.is_none());
        assert!(queue.is_empty());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Branded<'d, const ID: u8>(u32, PhantomData<*mut &'d ()>);

impl<const ID: u8> Branded<'_, ID> {
    pub fn try_new(raw: u32) -> Option<Self> {
        depot::raw::Link::item(Self(raw, PhantomData))
    }
}

// SAFETY: the reserved sentinel is outside the live branded range.
unsafe impl<const ID: u8> depot::raw::Link for Branded<'_, ID> {
    type Item = Self;

    const NONE: Self = Self(8, PhantomData);

    fn item(self) -> Option<Self> {
        (self.0 < Self::NONE.0).then_some(self)
    }

    fn some(item: Self) -> Self {
        item
    }
}

pub struct FixedNode {
    pub value: u32,
}

#[derive(Default)]
pub struct Counts {
    fresh: Cell<usize>,
    writes: Cell<usize>,
}

impl Counts {
    pub fn get(&self) -> (usize, usize) {
        (self.fresh.get(), self.writes.get() - self.fresh.get())
    }
}

pub struct Data;

impl From<(u32, &Counts)> for Data {
    fn from((_, counts): (u32, &Counts)) -> Self {
        counts.fresh.set(counts.fresh.get() + 1);
        Self
    }
}

impl From<(u32, &Counts)> for FixedNode {
    fn from((value, counts): (u32, &Counts)) -> Self {
        counts.writes.set(counts.writes.get() + 1);
        Self { value }
    }
}
