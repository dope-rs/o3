use crate::depot::{
    self,
    index::bitmap::{self, Access},
    queue::{
        Ring,
        indexed::fifo::Membership,
        links,
        round::sealed::ranked::{
            Position,
            plan::{self, Error, Install, Part},
        },
    },
};
use std::{alloc::Layout, cell::Cell, num::NonZero, ptr::NonNull, slice};

type Shape = bitmap::Shape<NonZero<u32>>;

pub trait Sealed {}

pub trait Order: Sized {
    type Offsets: Copy;
    fn layout(
        layout: &mut Layout,
        slots: usize,
        buckets: NonZero<u32>,
    ) -> Result<Self::Offsets, Error>;
    fn install(planes: Install<Self::Offsets>) -> Self;
    fn initialize(&self, position: Position);
    fn cycle(&self) -> Option<&Cycle>;
    fn ranks(&self) -> Option<&Buckets>;
}

pub struct Topology<const B: usize, const R: usize> {
    buckets: [Buckets; B],
    rings: [Cycle; R],
}

#[derive(Clone, Copy)]
pub struct Offsets {
    nodes: usize,
    heads: usize,
    words: usize,
    shape: Shape,
}

type Node = depot::raw::Node<Cell<Option<NonZero<u32>>>>;

pub struct Cycle {
    hooks: NonNull<links::Hook>,
    pub(super) head: links::raw::Cycle,
}

pub struct Buckets {
    nodes: NonNull<Node>,
    heads: NonNull<links::raw::List>,
    words: NonNull<bitmap::Word>,
    shape: Shape,
    minimum: Cell<Option<NonZero<u32>>>,
}

impl<const B: usize, const R: usize> Order for Topology<B, R> {
    type Offsets = ([Offsets; B], [usize; R]);

    fn layout(
        layout: &mut Layout,
        slots: usize,
        buckets: NonZero<u32>,
    ) -> Result<Self::Offsets, Error> {
        const { assert!(B <= 1 && R <= 1 && B + R != 0) }
        let shape = Shape::new(if B == 0 { NonZero::<u32>::MIN } else { buckets });
        let mut ranks = [Offsets {
            nodes: 0,
            heads: 0,
            words: 0,
            shape,
        }; B];
        for rank in &mut ranks {
            rank.nodes = plan::append::<Node>(layout, slots, Part::Nodes)?;
            rank.heads = plan::append::<links::raw::List>(layout, shape.bits(), Part::Heads)?;
            rank.words = plan::append::<bitmap::Word>(layout, shape.words(), Part::Words)?;
        }
        let mut rings = [0; R];
        for ring in &mut rings {
            *ring = plan::append::<links::Hook>(layout, slots, Part::Nodes)?;
        }
        Ok((ranks, rings))
    }

    fn install(Install(ptr, (ranks, rings)): Install<Self::Offsets>) -> Self {
        unsafe {
            Self {
                buckets: ranks.map(|offset| {
                    let items = Buckets {
                        nodes: ptr.add(offset.nodes).cast(),
                        heads: ptr.add(offset.heads).cast(),
                        words: ptr.add(offset.words).cast(),
                        shape: offset.shape,
                        minimum: Cell::new(None),
                    };
                    for i in 0..items.shape.bits() {
                        items.heads.add(i).write(links::raw::List::new());
                    }
                    for (i, word) in items.shape.fill(bitmap::Fill::Empty).enumerate() {
                        items.words.add(i).write(word);
                    }
                    items
                }),
                rings: rings.map(|offset| Cycle {
                    hooks: ptr.add(offset).cast(),
                    head: links::raw::Cycle::new(),
                }),
            }
        }
    }

    fn initialize(&self, Position(index): Position) {
        unsafe {
            for items in &self.buckets {
                items
                    .nodes
                    .add(index.get())
                    .write(Node::vacant(Cell::new(None), index, None));
            }
            for ring in &self.rings {
                ring.hooks.add(index.get()).write(links::Hook::new(index));
            }
        }
    }

    fn cycle(&self) -> Option<&Cycle> {
        self.rings.first()
    }

    fn ranks(&self) -> Option<&Buckets> {
        self.buckets.first()
    }
}

unsafe impl depot::raw::Hooks for Cycle {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        unsafe { self.hooks.add(index.get()).as_ref() }
    }
}

impl Cycle {
    pub(super) fn pick(&self, stop: Option<links::Index>) -> Option<links::Index> {
        let first = self.head.first()?;
        if Some(first) == stop {
            return None;
        }
        links::raw::Cycle::next(Ring::<_, true>(&self.head, self, first));
        Some(first)
    }
}

unsafe impl bitmap::raw::Words for Buckets {
    type Plane = ();
    type Size = NonZero<u32>;

    fn shape(&self) -> Shape {
        self.shape
    }

    fn words(&self, (): ()) -> &[bitmap::Word] {
        unsafe { slice::from_raw_parts(self.words.as_ptr(), self.shape.words()) }
    }
}

unsafe impl depot::raw::Hooks for Buckets {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        self.node(index).hook()
    }
}

impl Buckets {
    fn node(&self, index: links::Index) -> &Node {
        unsafe { self.nodes.add(index.get()).as_ref() }
    }

    fn head(&self, rank: NonZero<u32>) -> &links::raw::List {
        unsafe { self.heads.add(rank.get() as usize - 1).as_ref() }
    }

    fn next_rank(&self, rank: NonZero<u32>) -> Option<NonZero<u32>> {
        self.find((), rank.get() as usize).map(|row| row.position())
    }

    pub(super) fn first(&self) -> Option<links::Index> {
        self.head(self.minimum.get()?).first()
    }

    pub(super) fn following(&self, Position(index): Position) -> Option<Option<links::Index>> {
        let node = self.node(index);
        let rank = node.get()?;
        if let Some(next) = node.hook().next_index() {
            return Some(Some(next));
        }
        Some(
            self.next_rank(rank)
                .and_then(|rank| self.head(rank).first()),
        )
    }

    fn detach(&self, node: &Node, rank: NonZero<u32>) {
        let head = self.head(rank);
        unsafe { depot::raw::Hooks::unlink_raw(self, head, node.hook()) };
        if head.is_empty() {
            let row =
                bitmap::raw::Row::from_source(unsafe { depot::raw::Proof::physical(self, rank) });
            row.update::<false>(());
            if self.minimum.get() == Some(rank) {
                self.minimum.set(self.next_rank(rank));
            }
        }
    }

    pub(super) fn remove(&self, Position(index): Position) -> Membership {
        let node = self.node(index);
        let Some(rank) = node.get() else {
            return Membership::Detached;
        };
        node.set(None);
        self.detach(node, rank);
        Membership::Linked
    }

    pub(super) fn insert<const NEW: bool>(
        &self,
        Position(index): Position,
        depth: usize,
    ) -> Membership {
        let node = self.node(index);
        let prior = node.get();
        if !NEW && prior.is_none() {
            return Membership::Detached;
        }
        let row = bitmap::raw::Row::clamp(self, depth);
        let rank = row.position();
        let head = self.head(rank);
        let hook = node.hook();
        if prior == Some(rank) {
            if hook.prev_index().is_some() {
                unsafe {
                    depot::raw::Hooks::unlink_raw(self, head, hook);
                    depot::raw::Hooks::link_raw(self, head, index, hook);
                }
            }
            return Membership::Linked;
        }
        let first = head.first();
        if first.is_none() {
            row.update::<true>(());
            if self.minimum.get().is_none_or(|old| rank < old) {
                self.minimum.set(Some(rank));
            }
        }
        let before = if let Some(old) = prior {
            self.detach(node, old);
            Membership::Linked
        } else {
            Membership::Detached
        };
        node.set(Some(rank));
        let adjacent = first.map(|key| (key, self.node(key).hook()));
        unsafe { hook.push::<true, _>(head, index, links::Index::END, adjacent) };
        before
    }
}

const _: () = assert!(size_of::<Node>() == 3 * size_of::<u32>());
