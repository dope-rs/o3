use std::{alloc::Layout, convert::Infallible, mem::ManuallyDrop, ops::Range, ptr};

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::{self, entries, key},
        capacity,
        index::Initialized,
        queue::{indexed::keyed, links},
    },
    mem::Rejected,
};

type Handle<Tag> = key::Handle<Tag>;
type Fifo<Tag> = keyed::Fifo<Handle<Tag>>;
type Refusal<Tag> = Rejected<Handle<Tag>, key::Observation<{ u32::MAX }, Infallible>>;
type Held<'a, P, R, Tag, const LIVE: bool = true, const ISSUED: bool = false> = slab::raw::Entry<
    'a,
    Row<P, R, Tag>,
    { u32::MAX },
    entries::Exclusive,
    1,
    slab::Heap,
    LIVE,
    ISSUED,
>;

struct Node<P, Tag> {
    link: keyed::Link<Handle<Tag>>,
    value: P,
}

#[repr(u8)]
enum Row<P, R, Tag> {
    Pending(Node<P, Tag>),
    Ready(R),
}

#[repr(C)]
struct Arm<T> {
    tag: u8,
    value: T,
}

impl<P, R, Tag> Row<P, R, Tag> {
    unsafe fn node(&self) -> &Node<P, Tag> {
        unsafe { &(*ptr::from_ref(self).cast::<Arm<Node<P, Tag>>>()).value }
    }

    unsafe fn pending(&mut self) -> &mut P {
        unsafe {
            &mut (*ptr::from_mut(self).cast::<Arm<Node<P, Tag>>>())
                .value
                .value
        }
    }
}

pub struct Order<P, R, Tag = ()> {
    rows: slab::Store<Row<P, R, Tag>, Tag>,
    fifo: Fifo<Tag>,
}

pub enum Entry<'a, P, R, Tag = ()> {
    Pending(Member<'a, P, R, Tag>),
    Ready(Ready<'a, P, R, Tag>),
}

pub struct Vacant<'a, P, R, Tag = (), const ISSUED: bool = false> {
    entry: Held<'a, P, R, Tag, false, ISSUED>,
    fifo: &'a mut Fifo<Tag>,
}

pub struct Ready<'a, P, R, Tag = ()>(Held<'a, P, R, Tag>);

pub struct Member<'a, P, R, Tag = ()>(keyed::Slot<Cursor<'a, P, R, Tag>>);

struct Cursor<'a, P, R, Tag> {
    entry: Held<'a, P, R, Tag>,
    fifo: &'a mut Fifo<Tag>,
}

impl<P, R, Tag> Order<P, R, Tag> {
    pub const LAYOUT: Layout = Layout::new::<Row<P, R, Tag>>();

    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: slab::Store::try_new(capacity)?,
            fifo: Fifo::new(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn head(&self) -> Option<(Handle<Tag>, &P)> {
        let index = self.fifo.raw.first()?;
        let live =
            unsafe { depot::raw::Proof::<_, Initialized<()>>::initialized((&self.rows, index)) };
        let position = slab::raw::Position::from(live);
        let key = Handle::new(index.raw(), position.generation());
        Some((key, &unsafe { position.read().node() }.value))
    }

    pub fn front(&mut self) -> Option<Member<'_, P, R, Tag>> {
        let index = self.fifo.raw.first()?;
        let live = unsafe {
            depot::raw::Proof::<_, Initialized<()>>::initialized((&mut self.rows, index))
        };
        let entry = slab::raw::Occupied::from_live(live).entry;
        Some(Member::new(entry, &mut self.fifo))
    }

    pub fn at(&mut self, index: u32) -> Option<Vacant<'_, P, R, Tag>> {
        Some(Vacant {
            entry: slab::raw::Vacant::at(&mut self.rows, index)?.entry,
            fifo: &mut self.fifo,
        })
    }

    pub fn in_range(&mut self, range: Range<u32>) -> Option<Vacant<'_, P, R, Tag>> {
        Some(Vacant {
            entry: slab::raw::Vacant::in_range(&mut self.rows, range)?.entry,
            fifo: &mut self.fifo,
        })
    }

    pub fn entry(&mut self, key: Handle<Tag>) -> Result<Entry<'_, P, R, Tag>, Refusal<Tag>> {
        let entry = slab::raw::Occupied::try_new(&mut self.rows, key)?.entry;
        Ok(match entry.value() {
            Row::Pending(_) => Entry::Pending(Member::new(entry, &mut self.fifo)),
            Row::Ready(_) => Entry::Ready(Ready(entry)),
        })
    }
}

impl<'a, P, R, Tag> Vacant<'a, P, R, Tag> {
    pub fn issue(self) -> (Handle<Tag>, Vacant<'a, P, R, Tag, true>) {
        let key = Handle::new(self.entry.index().raw(), self.entry.generation());
        (
            key,
            Vacant {
                entry: self.entry.issue(),
                fifo: self.fifo,
            },
        )
    }
}

impl<'a, P, R, Tag, const ISSUED: bool> Vacant<'a, P, R, Tag, ISSUED> {
    pub fn push<const FRONT: bool>(self, value: P) -> Member<'a, P, R, Tag> {
        let link = keyed::Link::from(self.entry.index());
        let cursor = Cursor {
            entry: self.entry.install(Row::Pending(Node { link, value })),
            fifo: self.fifo,
        };
        let slot = keyed::Slot::<_, (), false>::from_source(unsafe {
            depot::raw::Proof::membership(cursor)
        });
        Member(slot.push::<FRONT>())
    }
}

unsafe impl<P, R, Tag> depot::raw::KeyOwner for Cursor<'_, P, R, Tag> {
    type Key = Handle<Tag>;

    fn key(&self) -> Self::Key {
        Handle::new(self.entry.index().raw(), self.entry.generation())
    }

    fn parts(&self) -> (links::Index, &keyed::Link<Self::Key>) {
        (
            self.entry.index(),
            &unsafe { self.entry.value().node() }.link,
        )
    }

    fn fifo(&self) -> &Fifo<Tag> {
        self.fifo
    }

    fn link(
        live: depot::raw::Proof<(&Self, links::Index), Initialized<()>>,
    ) -> &keyed::Link<Self::Key> {
        let (cursor, index) = live.into_inner();
        &unsafe { cursor.entry.core().read(index).node() }.link
    }
}

unsafe impl<P, R, Tag> depot::raw::KeyFinish<true> for Cursor<'_, P, R, Tag> {}

impl<'a, P, R, Tag> Member<'a, P, R, Tag> {
    fn new(entry: Held<'a, P, R, Tag>, fifo: &'a mut Fifo<Tag>) -> Self {
        let cursor = Cursor { entry, fifo };
        Self(keyed::Slot::from_source(unsafe {
            depot::raw::Proof::membership(cursor)
        }))
    }

    pub fn key(&self) -> Handle<Tag> {
        self.0.key()
    }

    pub fn is_front(&self) -> bool {
        self.0.parts().1.prev_index().is_none()
    }

    pub fn has_next(&self) -> bool {
        self.0.successor().is_some()
    }

    pub fn get(&self) -> &P {
        &unsafe { self.0.owner.entry.value().node() }.value
    }

    pub fn into_mut(self) -> &'a mut P {
        unsafe { self.0.release().entry.into_mut().pending() }
    }

    pub fn move_to_back(self) {
        self.0.move_to_back();
    }

    fn detach(self) -> Held<'a, P, R, Tag> {
        let (index, hook) = self.0.parts();
        let queue = &self.0.owner.fifo.raw;
        unsafe { queue.detach_hook::<false, 0, _>(&self.0, index, hook) };
        self.0.owner.entry
    }

    pub fn discard(self) {
        self.detach().issue();
    }

    pub fn complete(self, ready: R) -> P {
        let row = self.detach().into_mut();
        unsafe {
            let value = ptr::read(row.pending());
            ptr::write(row, Row::Ready(ready));
            value
        }
    }
}

impl<P, R, Tag> Ready<'_, P, R, Tag> {
    pub fn remove(self) -> R {
        let row = ManuallyDrop::new(self.0.remove());
        unsafe { ptr::addr_of!((*ptr::from_ref(&*row).cast::<Arm<R>>()).value).read() }
    }
}

const _: () = {
    assert!(size_of::<Ready<'_, u64, u8>>() == 2 * size_of::<usize>());
    assert!(size_of::<Order<u64, u8>>() == size_of::<slab::Store<u64>>() + 2 * size_of::<u32>());
};
