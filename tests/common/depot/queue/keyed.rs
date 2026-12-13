use o3::{
    alloc, depot,
    depot::{
        arena::slab::key,
        capacity,
        index::Initialized,
        queue::{
            indexed::keyed::{self, Fifo, Link},
            links,
        },
    },
};

pub struct Slots {
    links: Vec<Link<key::Handle>>,
    roots: [Fifo<key::Handle>; 2],
}

impl Slots {
    pub fn initial(index: u32) -> key::Handle {
        key::Handle::from_parts(key::Parts::new(index, key::Generation::MIN))
    }

    pub fn try_occupied(cap: capacity::Count) -> Result<Self, alloc::Error> {
        let mut slots = Self {
            links: alloc::Global.try_vec(cap.get())?,
            roots: [Fifo::new(), Fifo::new()],
        };
        for index in links::Index::positions(0..cap.raw()) {
            slots.links.push(Link::from(index));
            let selected = Selected {
                owner: slots.queues(),
                index,
            };
            unsafe { selected.slot::<false>() }.push::<false>();
        }
        Ok(slots)
    }

    fn queues(&mut self) -> Queues<'_> {
        let [a, b] = &mut self.roots;
        Queues {
            links: &self.links,
            roots: [a, b],
        }
    }

    pub fn front(&mut self) -> Option<keyed::Slot<Selected<'_>>> {
        let (owner, index) = Fifo::first(self.queues())?.into_inner();
        Some(unsafe { Selected { owner, index }.slot() })
    }

    pub fn is_empty(&self) -> bool {
        self.roots.iter().all(Fifo::is_empty)
    }
}

struct Queues<'a> {
    links: &'a [Link<key::Handle>],
    roots: [&'a mut Fifo<key::Handle>; 2],
}

pub struct Selected<'a> {
    owner: Queues<'a>,
    index: links::Index,
}

// SAFETY: private construction borrows both FIFOs and their nodes from one owner.
unsafe impl depot::raw::KeySource for Queues<'_> {
    type Key = key::Handle;

    fn fifo(&self) -> &Fifo<key::Handle> {
        self.roots[0]
    }
}

unsafe impl depot::raw::KeyOwner for Selected<'_> {
    type Key = key::Handle;

    fn key(&self) -> Self::Key {
        Slots::initial(self.index.raw())
    }

    fn parts(&self) -> (links::Index, &keyed::Link<Self::Key>) {
        (self.index, &self.owner.links[self.index.get()])
    }

    fn fifo(&self) -> &Fifo<key::Handle> {
        depot::raw::KeySource::fifo(&self.owner)
    }

    fn link(live: depot::raw::Proof<(&Self, links::Index), Initialized<()>>) -> &Link<key::Handle> {
        let (selected, index) = live.into_inner();
        &selected.owner.links[index.get()]
    }
}

impl Selected<'_> {
    unsafe fn slot<const LINKED: bool>(self) -> keyed::Slot<Self, (), LINKED> {
        keyed::Slot::from_source(unsafe { depot::raw::Proof::membership(self) })
    }

    pub fn transfer(cursor: keyed::Slot<Self>) -> keyed::Slot<Self> {
        let mut selected = cursor.remove().release();
        selected.owner.roots.swap(0, 1);
        unsafe { selected.slot::<false>() }.push::<false>()
    }
}

unsafe impl depot::raw::KeyFinish<false> for Selected<'_> {}
