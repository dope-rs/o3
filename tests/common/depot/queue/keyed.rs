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

struct Node {
    index: links::Index,
    link: Link<key::Handle>,
}

pub struct Slots {
    nodes: Vec<Node>,
    roots: [Fifo<key::Handle>; 2],
}

impl Slots {
    pub fn initial(index: u32) -> key::Handle {
        key::Handle::from_parts(key::Parts::new(index, key::Generation::MIN))
    }

    pub fn queues<const REVERSE: bool>(&mut self) -> Queues<'_> {
        let [a, b] = &mut self.roots;
        Queues {
            slots: &self.nodes,
            roots: if REVERSE { [b, a] } else { [a, b] },
        }
    }

    pub fn try_seed<const REVERSE: bool>(
        &mut self,
        indices: impl IntoIterator<Item = usize>,
    ) -> Result<(), key::Handle> {
        let mut queues = self.queues::<REVERSE>();
        for index in indices {
            let node = &queues.slots[index];
            let key = Self::initial(node.index.raw());
            if node.link.is_linked(key) {
                return Err(key);
            }
            let selected = Selected {
                owner: queues,
                node,
            };
            // SAFETY: the checked node is canonically detached in this exact root.
            let vacant = unsafe { selected.slot::<false>() };
            queues = vacant.push::<false>().release().owner;
        }
        Ok(())
    }

    pub fn try_occupied(cap: capacity::Count) -> Result<Self, alloc::Error> {
        let mut nodes = alloc::Global.try_vec(cap.get())?;
        nodes.extend(links::Index::positions(0..cap.raw()).map(|index| Node {
            index,
            link: Link::from(index),
        }));
        Ok(Self {
            nodes,
            roots: [Fifo::new(), Fifo::new()],
        })
    }

    pub fn drain_order(&mut self) -> Result<(), usize> {
        for index in 0..self.nodes.len() {
            let cursor = self.queues::<false>().front().ok_or(index)?;
            assert_eq!(cursor.key(), Self::initial(index as u32));
            cursor.remove().release();
        }
        assert!(self.roots[0].is_empty());
        Ok(())
    }
}

pub struct Queues<'a> {
    slots: &'a [Node],
    roots: [&'a mut Fifo<key::Handle>; 2],
}

pub struct Selected<'a> {
    owner: Queues<'a>,
    node: &'a Node,
}

// SAFETY: private construction borrows both FIFOs and their nodes from one owner.
unsafe impl depot::raw::KeySource for Queues<'_> {
    type Key = key::Handle;

    fn fifo(&self) -> &Fifo<key::Handle> {
        self.roots[0]
    }
}

impl<'a> Queues<'a> {
    unsafe fn project_node(&self, index: links::Index) -> &'a Node {
        // SAFETY: callers retain this index's initialization in the original root.
        unsafe { self.slots.get_unchecked(index.get()) }
    }

    pub fn front(self) -> Option<keyed::Slot<Selected<'a>>> {
        let next = Self::select(Fifo::first(self)?);
        Some(unsafe { next.slot() })
    }

    fn select(live: depot::raw::Proof<(Self, links::Index), Initialized<()>>) -> Selected<'a> {
        let (owner, index) = live.into_inner();
        // SAFETY: the consumed proof retains this exact initialized slot and root.
        let node = unsafe { owner.project_node(index) };
        Selected { owner, node }
    }
}

// SAFETY: selection retains the complete exclusive root and its initialized
// index; only a detached Route can change the selected FIFO.
unsafe impl depot::raw::KeyOwner for Selected<'_> {
    type Key = key::Handle;

    fn key(&self) -> Self::Key {
        Slots::initial(self.node.index.raw())
    }

    fn parts(&self) -> (links::Index, &keyed::Link<Self::Key>) {
        (self.node.index, &self.node.link)
    }

    fn fifo(&self) -> &Fifo<key::Handle> {
        depot::raw::KeySource::fifo(&self.owner)
    }

    fn link(live: depot::raw::Proof<(&Self, links::Index), Initialized<()>>) -> &Link<key::Handle> {
        let (selected, index) = live.into_inner();
        // SAFETY: the retained selected owner supplies this initialized member.
        &unsafe { selected.owner.project_node(index) }.link
    }
}

impl Selected<'_> {
    unsafe fn slot<const LINKED: bool>(self) -> keyed::Slot<Self, (), LINKED> {
        keyed::Slot::from_source(unsafe { depot::raw::Proof::membership(self) })
    }

    pub fn unlink_step(cursor: keyed::Slot<Self>) -> Result<keyed::Slot<Self>, keyed::Slot<Self>> {
        let (selected, index) = cursor.advance()?.into_inner();
        // SAFETY: advance returned the current member and its live successor.
        let owner = unsafe { selected.slot::<true>() }.remove().release().owner;
        // SAFETY: removing that member preserves the successor in this same FIFO.
        let next = Queues::select(unsafe { depot::raw::Proof::initialized((owner, index)) });
        Ok(unsafe { next.slot() })
    }

    pub fn transfer(cursor: keyed::Slot<Self>) -> keyed::Slot<Self> {
        let mut selected = cursor.remove().release();
        selected.owner.roots.swap(0, 1);
        unsafe { selected.slot::<false>() }.push::<false>()
    }
}

// SAFETY: the original initialized slot and exclusive root remain valid
// in either the linked or detached membership phase.
unsafe impl<const LINKED: bool> depot::raw::KeyFinish<LINKED> for Selected<'_> {}
