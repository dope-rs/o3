use std::{cell::Cell, mem::MaybeUninit, num::NonZero};

use crate::{
    alloc::{self, plane},
    depot::{
        self, capacity,
        queue::{
            At, Attach, Linked,
            links::{self, Index},
            resident,
            round::{Join, Position},
        },
    },
};

#[derive(Default)]
struct Group<C> {
    state: C,
    chain: links::raw::Chain,
}

type Node<C> = depot::raw::Node<Group<C>>;
type Link = depot::raw::Node<Index>;
type Extent<C> = alloc::raw::Columns<Node<C>, Cell<MaybeUninit<Link>>, (), (), NonZero<u32>, u32>;

pub struct Owners<C, E = ()> {
    groups: alloc::raw::Block<Extent<C>, links::raw::Cycle, (), Node<C>>,
    context: E,
}

pub struct Lane<'a, C, E = ()> {
    pub(super) owners: &'a Owners<C, E>,
    index: Index,
}

impl<C: Default, E: Default> Owners<C, E> {
    pub(super) fn try_new(
        count: capacity::Count,
        lanes: NonZero<u32>,
    ) -> Result<Self, alloc::Error> {
        let extent = Extent::<C>::pair(lanes, count.raw());
        let fill = alloc::raw::Uninit::try_new(extent)?.fill::<plane::Root>();
        let memory = resident::seed::<false, _, _>(fill);
        Ok(Self {
            groups: memory
                .fill::<plane::Tail>()
                .blank()
                .finish(links::raw::Cycle::new()),
            context: E::default(),
        })
    }
}

unsafe impl<C, E> depot::raw::Hooks for Owners<C, E> {
    unsafe fn hook_raw(&self, index: Index) -> &links::Hook {
        self.link(index).hook()
    }
}

impl<C, E> Owners<C, E> {
    pub fn context(&self) -> &E {
        &self.context
    }

    pub fn lane(&self, index: Index) -> Option<Lane<'_, C, E>> {
        self.groups.as_ref().get(index.get())?;
        Some(self.at(index))
    }

    pub fn is_empty(&self) -> bool {
        self.groups.state.is_empty()
    }

    pub(super) fn admit(&self, exact: Option<Index>) -> Option<&Self> {
        if let Some(index) = exact {
            self.lane(index)?;
        }
        Some(self)
    }

    pub(super) fn state(&self, exact: Option<Index>) -> Option<&C> {
        Some(self.at(exact?).state())
    }

    pub(super) fn at(&self, index: Index) -> Lane<'_, C, E> {
        Lane {
            owners: self,
            index,
        }
    }

    fn cell(&self, index: Index) -> &Cell<MaybeUninit<Link>> {
        Index::resolve(unsafe { At::new(self.groups.tail(), index) })
    }

    fn link(&self, index: Index) -> &Link {
        unsafe { (&*self.cell(index).as_ptr()).assume_init_ref() }
    }

    pub(super) fn member(&self, index: Index) -> Lane<'_, C, E> {
        self.at(**self.link(index))
    }

    pub(super) fn append(&self, index: Index) -> Index {
        let node = self.link(index);
        let lane = **node;
        let hook = node.hook();
        if !index.is_linked(hook) {
            let vacant = unsafe { At::new(hook, index) }.claim_hook();
            Attach(self.at(lane).join(), vacant).push();
        }
        lane
    }

    pub(super) fn head(&self, exact: Option<Index>) -> Option<Position> {
        let (lane, index) = match exact {
            Some(lane) => (lane, self.at(lane).group().chain.first()?),
            None => {
                let lane = self.groups.state.first()?;
                (lane, unsafe { self.at(lane).group().chain.front_key() })
            }
        };
        Some(Position { lane, index })
    }
}

impl<'a, C, E> Lane<'a, C, E> {
    fn group(&self) -> &'a Group<C> {
        Index::resolve::<Node<C>>(unsafe { At::new(self.owners.groups.as_ref(), self.index) })
    }

    pub fn state(&self) -> &'a C {
        &self.group().state
    }

    pub fn is_empty(&self) -> bool {
        self.group().chain.is_empty()
    }

    fn join(&self) -> Join<'a, Owners<C, E>, [Node<C>]> {
        Join {
            hooks: self.owners,
            lanes: self.owners.groups.as_ref(),
            entries: &self.group().chain,
            active: &self.owners.groups.state,
            index: self.index,
        }
    }

    pub(super) fn install(&self, index: Index) {
        self.owners
            .cell(index)
            .set(MaybeUninit::new(Link::vacant(self.index, index, None)));
    }

    pub(super) fn enqueue(&self, index: Index) {
        let vacant = unsafe { At::new(self.owners, index) }.claim();
        Attach(self.join(), vacant).push();
    }

    pub(super) fn unlink<const FRONT: bool>(&self, index: Index) {
        let hook = self.owners.link(index).hook();
        if FRONT || index.is_linked(hook) {
            Linked::<_, FRONT, false>(self.join(), index, hook)
                .detach::<FRONT>()
                .idle();
        }
    }
}

const _: () = {
    assert!(size_of::<Link>() == 3 * size_of::<u32>());
    assert!(size_of::<Node<[u64; 2]>>() == 4 * size_of::<u64>());
    assert!(size_of::<Owners<()>>() == 4 * size_of::<usize>());
    assert!(size_of::<Option<Lane<'static, ()>>>() == 2 * size_of::<usize>());
};
