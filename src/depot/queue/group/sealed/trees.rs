use std::{marker, mem, num::NonZero};

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::key,
        array::Index,
        index::Initialized,
        queue::{
            group::{self, Place, capacity},
            indexed::slab,
            links,
        },
    },
};

pub(in crate::depot::queue::group) enum Tag {}
enum BranchTag {}

enum Link {
    Owner(Node<Tag>),
    Branch(Node<BranchTag>),
}

pub(in crate::depot::queue::group) enum Error {
    Owners,
    Branches,
}

pub(in crate::depot::queue::group) struct Entry<const LANES: usize> {
    key: u64,
    pub(in crate::depot::queue::group) heads: [Option<Node<group::EntryTag>>; LANES],
    pub(in crate::depot::queue::group) tails: [Option<Node<group::EntryTag>>; LANES],
}

impl<const LANES: usize> Entry<LANES> {
    fn new(key: u64) -> Self {
        Self {
            key,
            heads: [const { None }; LANES],
            tails: [const { None }; LANES],
        }
    }
}

type Found<'a, const N: usize> = (&'a Entry<N>, &'a Node<Tag>, Option<Place>);

pub(in crate::depot::queue::group) struct Tree<const LANES: usize> {
    map: Entries<LANES>,
    branches: Branches,
    root: Option<Link>,
    pub(in crate::depot::queue::group) lengths: [u32; LANES],
}

pub(in crate::depot::queue::group) struct Root<'a, const LANES: usize> {
    map: &'a mut Entries<LANES>,
    branches: &'a mut Branches,
    link: &'a mut Link,
}

pub(in crate::depot::queue::group) struct Binding {
    pub(in crate::depot::queue::group) owner: Node<Tag>,
    pub(in crate::depot::queue::group) origin: Origin,
}

pub(in crate::depot::queue::group) enum Origin {
    Existing,
    Inserted(Option<Place>),
}

impl Binding {
    pub(in crate::depot::queue::group) fn existing(owner: &Node<Tag>) -> Self {
        Self {
            owner: Node::new(owner.index()),
            origin: Origin::Existing,
        }
    }

    pub(in crate::depot::queue::group) fn node(&self) -> links::Index {
        self.owner.index()
    }
}

impl<const LANES: usize> Tree<LANES> {
    pub(in crate::depot::queue::group) fn clear(&mut self) {
        self.root = None;
        self.lengths = [0; LANES];
        while self.map.pop_front().is_some() {}
        while self.branches.pop_front().is_some() {}
    }

    pub(in crate::depot::queue::group) const fn record_bytes() -> usize {
        mem::size_of::<Entry<LANES>>()
            + mem::size_of::<key::Handle<Tag, { u32::MAX }, links::Index>>()
            + mem::size_of::<links::Hook>()
            + mem::size_of::<Branch>()
            + mem::size_of::<key::Handle<BranchTag, { u32::MAX }, links::Index>>()
            + mem::size_of::<links::Hook>()
    }

    pub(in crate::depot::queue::group) fn try_new(
        capacity: capacity::Count<LANES>,
    ) -> Result<Self, alloc::Error> {
        let count = capacity.count();
        Ok(Self {
            map: slab::Slab::try_from(count)?,
            branches: slab::Slab::try_from(count)?,
            root: None,
            lengths: [0; LANES],
        })
    }

    pub(in crate::depot::queue::group) fn find(&self, key: u64) -> Option<Found<'_, LANES>> {
        let (owner, place) = if let Some(Link::Owner(owner)) = &self.root {
            (owner, None)
        } else {
            let (owner, place) = fork(self, key)?;
            (owner, Some(place))
        };
        let entry = self.get(owner);
        (entry.key == key).then_some((entry, owner, place))
    }

    pub(in crate::depot::queue::group) fn get(&self, owner: &Node<Tag>) -> &Entry<LANES> {
        depot::raw::Project::project(unsafe { Live::initialized((&self.map, owner.index())) })
    }

    pub(in crate::depot::queue::group) fn get_mut(
        &mut self,
        owner: &Node<Tag>,
    ) -> &mut Entry<LANES> {
        let live = unsafe { Live::initialized((&mut self.map, owner.index())) };
        depot::raw::Project::project(live).into_mut()
    }

    pub(in crate::depot::queue::group) fn intern(
        &mut self,
        key: u64,
    ) -> Result<(Root<'_, LANES>, Binding), Error> {
        let Self {
            map,
            branches,
            root,
            ..
        } = self;
        match root {
            Some(link) => {
                let mut view = Root {
                    map,
                    branches,
                    link,
                };
                let binding = view.intern(key)?;
                Ok((view, binding))
            }
            None => {
                let owner = map.vacant().ok_or(Error::Owners)?.insert(Entry::new(key));
                let index = owner.index();
                let link = root.insert(Link::Owner(Node::new(index)));
                let binding = Binding {
                    owner: Node::new(index),
                    origin: Origin::Inserted(None),
                };
                let view = Root {
                    map,
                    branches,
                    link,
                };
                Ok((view, binding))
            }
        }
    }

    fn remove(&mut self, owner: &Node<Tag>, branch: Option<Place>) {
        let live = unsafe { Live::initialized((&mut self.map, owner.index())) };
        let resident = depot::raw::Project::project(live);
        if let Some((index, parent)) = branch {
            let key = resident.as_ref().key;
            let live = unsafe { Live::initialized((&mut self.branches, index)) };
            let branch = depot::raw::Project::project(live);
            let (removed, spare) = branch.detach().into_spare();
            let sibling = removed.sibling(key);
            if let Some(parent) = parent {
                let live = unsafe { Live::initialized((&mut *spare.core, parent)) };
                let node = depot::raw::Project::project(live);
                *node.into_mut().child_mut(key) = sibling;
            } else {
                self.root = Some(sibling);
            }
        } else {
            self.root = None;
        }
        resident.detach().discard();
    }

    pub(in crate::depot::queue::group) fn cancel(&mut self, bindings: &[Binding]) {
        for binding in bindings.iter().rev() {
            if let Origin::Inserted(branch) = binding.origin {
                self.remove(&binding.owner, branch);
            }
        }
    }
}

impl<const LANES: usize> Root<'_, LANES> {
    pub(in crate::depot::queue::group) fn intern(&mut self, key: u64) -> Result<Binding, Error> {
        let Self {
            map,
            branches,
            link,
        } = self;
        let mut indices = [mem::MaybeUninit::uninit(); u64::BITS as usize];
        let (existing, length) = match &**link {
            Link::Owner(owner) => (owner, None),
            Link::Branch(branch) => {
                let mut current = branch;
                indices[0].write(current.index());
                let mut len = NonZero::<usize>::MIN;
                let owner = loop {
                    let live = unsafe { Live::initialized((&**branches, current.index())) };
                    let branch = depot::raw::Project::project(live);
                    current = match branch.child(key) {
                        Link::Owner(owner) => break owner,
                        Link::Branch(branch) => branch,
                    };
                    // SAFETY: decreasing one-bit masks bound the prefix to 64 entries,
                    // and its incremented length remains nonzero.
                    unsafe {
                        indices.get_unchecked_mut(len.get()).write(current.index());
                        len = NonZero::new_unchecked(len.get() + 1);
                    }
                };
                (owner, Some(len))
            }
        };
        let live = unsafe { Live::initialized((&**map, existing.index())) };
        let entry = depot::raw::Project::project(live);
        let Some(mask) = Mask::between(key, entry.key) else {
            return Ok(Binding::existing(existing));
        };
        let owner = map.vacant().ok_or(Error::Owners)?.insert(Entry::new(key));
        let mut parent = None;
        if let Some(mut position) = length {
            loop {
                // SAFETY: this position retains an initialized index in this exact path.
                let index = unsafe { indices.get_unchecked(position.get() - 1).assume_init_read() };
                // SAFETY: the path retains this live branch under the exclusive tree loan.
                let live = unsafe { Live::initialized((&**branches, index)) };
                let branch = depot::raw::Project::project(live);
                if branch.mask > mask {
                    parent = Some(index);
                    break;
                }
                let Some(next) = NonZero::new(position.get() - 1) else {
                    break;
                };
                position = next;
            }
        }
        let Some(vacant) = branches.vacant() else {
            owner.detach().discard();
            return Err(Error::Branches);
        };
        let added = Node::new(vacant.index);
        let index = owner.index();
        let value = Branch::insert(
            link.edge(vacant.core, parent, key),
            mask,
            added,
            Node::new(index),
            key,
        );
        let branch = vacant.insert(value);
        Ok(Binding {
            owner: Node::new(index),
            origin: Origin::Inserted(Some((branch.index(), parent))),
        })
    }
}

impl<const LANES: usize> Tree<LANES> {
    pub(in crate::depot::queue::group) fn detach<const PRUNE: bool>(
        &mut self,
        owner: &Node<Tag>,
        lane: Index<LANES>,
        next: Option<Node<group::EntryTag>>,
    ) {
        *lane.get_mut(&mut self.lengths) -= 1;
        let entry = self.get_mut(owner);
        if next.is_none() {
            if PRUNE
                && entry
                    .heads
                    .iter()
                    .enumerate()
                    .all(|(index, head)| index == lane.index() || head.is_none())
            {
                self.last(owner);
                return;
            }
            *lane.get_mut(&mut entry.tails) = None;
        }
        *lane.get_mut(&mut entry.heads) = next;
    }

    pub(in crate::depot::queue::group) fn prune(
        &mut self,
        owner: &Node<Tag>,
        known: Option<&Option<Place>>,
    ) {
        if self.get(owner).heads.iter().all(Option::is_none) {
            match known {
                Some(&branch) => self.remove(owner, branch),
                None => self.last(owner),
            }
        }
    }

    fn last(&mut self, owner: &Node<Tag>) {
        let key = self.get(owner).key;
        let branch = fork(self, key).map(|found| found.1);
        self.remove(owner, branch);
    }
}

const _: () = {
    assert!(mem::size_of::<Root<'static, 1>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Link>>() == mem::size_of::<Link>());
    assert!(mem::size_of::<Entry<1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Entry<2>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Place>>() == 2 * mem::size_of::<u32>());
    assert!(mem::size_of::<Binding>() <= 4 * mem::size_of::<u32>());
    assert!(mem::size_of::<Result<Binding, Error>>() <= 2 * mem::size_of::<usize>());
};

/// Radix nodes and branches share the same admitted lane capacity.
type Entries<const N: usize> = slab::Slab<Entry<N>, Tag>;
type Branches = slab::Slab<Branch, BranchTag>;
type Live<S> = depot::raw::Proof<(S, links::Index), Initialized<links::Hook>>;

fn fork<const N: usize>(tree: &Tree<N>, key: u64) -> Option<(&Node<Tag>, Place)> {
    let Some(Link::Branch(first)) = &tree.root else {
        return None;
    };
    let mut index = first.index();
    let mut parent = None;
    loop {
        let live = unsafe { Live::initialized((&tree.branches, index)) };
        let branch = depot::raw::Project::project(live);
        match branch.child(key) {
            Link::Owner(owner) => return Some((owner, (index, parent))),
            Link::Branch(child) => {
                parent = Some(index);
                index = child.index();
            }
        }
    }
}

impl Link {
    fn edge<'a>(
        &'a mut self,
        branches: &'a mut Branches,
        parent: Option<links::Index>,
        key: u64,
    ) -> &'a mut Self {
        match parent {
            Some(index) => {
                let live = unsafe { Live::initialized((branches, index)) };
                depot::raw::Project::project(live).into_mut().child_mut(key)
            }
            None => self,
        }
    }
}

/// An affine link retained inside its allocation-owning ledger.
#[repr(transparent)]
pub(in crate::depot::queue::group) struct Node<Tag>(
    links::Index,
    marker::PhantomData<key::Handle<Tag, { u32::MAX }, links::Index>>,
);

impl<Tag> Node<Tag> {
    pub(in crate::depot::queue::group) fn new(index: links::Index) -> Self {
        Self(index, marker::PhantomData)
    }

    pub(in crate::depot::queue::group) fn index(&self) -> links::Index {
        self.0
    }
}

const _: () = {
    assert!(size_of::<Node<()>>() == size_of::<links::Index>());
    assert!(size_of::<Option<Node<()>>>() == size_of::<links::Index>());
};

struct Branch {
    mask: Mask,
    children: (Link, Link),
}

impl Branch {
    fn insert(
        edge: &mut Link,
        mask: Mask,
        branch: Node<BranchTag>,
        owner: Node<Tag>,
        key: u64,
    ) -> Self {
        let old = mem::replace(edge, Link::Branch(branch));
        let added = Link::Owner(owner);
        let children = if mask.contains(key) {
            (old, added)
        } else {
            (added, old)
        };
        Self { mask, children }
    }
    fn child(&self, key: u64) -> &Link {
        if self.mask.contains(key) {
            &self.children.1
        } else {
            &self.children.0
        }
    }
    fn child_mut(&mut self, key: u64) -> &mut Link {
        if self.mask.contains(key) {
            &mut self.children.1
        } else {
            &mut self.children.0
        }
    }
    fn sibling(self, key: u64) -> Link {
        if self.mask.contains(key) {
            self.children.0
        } else {
            self.children.1
        }
    }
}

const _: () = assert!(mem::size_of::<Branch>() == 3 * mem::size_of::<usize>());

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Mask(NonZero<u64>);

impl Mask {
    fn between(key: u64, existing: u64) -> Option<Self> {
        Some(Self(NonZero::new(key ^ existing)?.isolate_highest_one()))
    }

    fn contains(self, key: u64) -> bool {
        key & self.0.get() != 0
    }
}
