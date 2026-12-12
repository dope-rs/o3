use std::{marker, mem, num::NonZero, ops};

use crate::{
    alloc,
    depot::{
        arena::slab::key,
        array::Index,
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

pub(in crate::depot::queue::group) enum Error<const LANES: usize> {
    Owners(capacity::Count<LANES>),
    Branches(capacity::Count<LANES>),
}

pub(in crate::depot::queue::group) struct Entry<const LANES: usize> {
    pub(in crate::depot::queue::group) key: u64,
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

    pub(in crate::depot::queue::group) fn detach(
        &mut self,
        lane: Index<LANES>,
        next: Option<Node<group::EntryTag>>,
    ) {
        *lane.get_mut(&mut self.heads) = next;
        if lane.get(&self.heads).is_none() {
            *lane.get_mut(&mut self.tails) = None;
        }
    }
}

pub(in crate::depot::queue::group) struct Tree<const LANES: usize> {
    map: Entries<LANES>,
    branches: Branches<LANES>,
    root: mem::MaybeUninit<Link>,
}

#[repr(transparent)]
pub(in crate::depot::queue::group) struct Root<'a, const LANES: usize>(&'a mut Tree<LANES>);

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
        Ok(Self {
            map: slab::Slab::try_from(capacity)?,
            branches: slab::Slab::try_from(capacity)?,
            root: mem::MaybeUninit::uninit(),
        })
    }

    fn root(&self) -> Option<&Link> {
        if self.map.is_empty() {
            return None;
        }
        // SAFETY: this joint owner initializes its root exactly while map is nonempty.
        Some(unsafe { self.root.assume_init_ref() })
    }

    pub(in crate::depot::queue::group) fn find(&self, key: u64) -> Option<&Entry<LANES>> {
        let (owner, _) = self.root()?.leaf(&self.branches, key);
        let entry = self.get(owner);
        (entry.key == key).then_some(entry)
    }

    pub(in crate::depot::queue::group) fn select(
        &mut self,
        key: u64,
        lane: Index<LANES>,
    ) -> Option<(Node<Tag>, Option<Place>)> {
        let (owner, place) = self.root()?.leaf(&self.branches, key);
        let entry = self.get(owner);
        if entry.key != key || lane.get(&entry.heads).is_none() {
            return None;
        }
        Some((Node::new(owner.index()), place))
    }

    pub(in crate::depot::queue::group) fn get(&self, owner: &Node<Tag>) -> &Entry<LANES> {
        owner.bind(&self.map)
    }

    pub(in crate::depot::queue::group) fn get_mut(
        &mut self,
        owner: &Node<Tag>,
    ) -> &mut Entry<LANES> {
        owner.bind(&mut self.map).into_mut()
    }

    pub(in crate::depot::queue::group) fn intern(
        &mut self,
        key: u64,
    ) -> Result<(Root<'_, LANES>, Binding), Error<LANES>> {
        let binding = if self.map.is_empty() {
            let capacity = self.map.capacity();
            let owner = self
                .map
                .vacant()
                .ok_or(Error::Owners(capacity))?
                .insert(Entry::new(key));
            self.root.write(Link::Owner(Node::new(owner.index)));
            Binding {
                owner: Node::new(owner.index),
                origin: Origin::Inserted(None),
            }
        } else {
            Root(self).intern(key)?
        };
        Ok((Root(self), binding))
    }

    fn remove(&mut self, owner: &Node<Tag>, branch: Option<Place>) {
        let resident = owner.bind(&mut self.map);
        if let Some((index, parent)) = branch {
            let key = resident.as_ref().key;
            let branch = Node::<BranchTag>::new(index).bind(&mut self.branches);
            let (removed, spare) = branch.detach().into_spare();
            // SAFETY: a retained branch keeps the root initialized until unlink completes.
            let root = unsafe { self.root.assume_init_mut() };
            *root.edge(spare.core, parent, key) = removed.sibling(key);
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
    pub(in crate::depot::queue::group) fn intern(
        &mut self,
        key: u64,
    ) -> Result<Binding, Error<LANES>> {
        let Tree {
            map,
            branches,
            root,
        } = &mut *self.0;
        // SAFETY: Root is constructed only while its exclusive tree has a live owner.
        let root = unsafe { root.assume_init_mut() };
        let capacity = map.capacity();
        let mut indices = [mem::MaybeUninit::uninit(); u64::BITS as usize];
        let (existing, length) = match &*root {
            Link::Owner(owner) => (owner, None),
            Link::Branch(branch) => {
                let mut current = branch;
                indices[0].write(current.index());
                let mut len = NonZero::<usize>::MIN;
                let owner = loop {
                    let branch: &Branch = current.bind(&*branches);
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
        let entry: &Entry<LANES> = existing.bind(&*map);
        let Some(mask) = Mask::between(key, entry.key) else {
            return Ok(Binding::existing(existing));
        };
        let owner = map
            .vacant()
            .ok_or(Error::Owners(capacity))?
            .insert(Entry::new(key));
        let mut parent = None;
        if let Some(mut position) = length {
            loop {
                // SAFETY: this position retains an initialized index in this exact path.
                let index = unsafe { indices.get_unchecked(position.get() - 1).assume_init_read() };
                // SAFETY: the path retains this live branch under the exclusive tree loan.
                let branch: &Branch =
                    unsafe { crate::depot::raw::Proof::new((&*branches, index)) }.into();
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
        let capacity = branches.capacity();
        let Some(vacant) = branches.vacant() else {
            owner.detach().discard();
            return Err(Error::Branches(capacity));
        };
        let added = Node::new(vacant.index);
        let value = Branch::insert(
            root.edge(vacant.core, parent, key),
            mask,
            added,
            Node::new(owner.index),
            key,
        );
        let branch = vacant.insert(value);
        Ok(Binding {
            owner: Node::new(owner.index),
            origin: Origin::Inserted(Some((branch.index, parent))),
        })
    }
}

impl<const LANES: usize> Tree<LANES> {
    pub(in crate::depot::queue::group) fn restore(
        &mut self,
        owner: Node<Tag>,
        lane: Index<LANES>,
        key: key::Handle<group::EntryTag, { u32::MAX }, links::Index>,
    ) -> (Node<Tag>, Option<Node<group::EntryTag>>) {
        let entry = self.get_mut(&owner);
        let next = lane.get_mut(&mut entry.heads).replace(Node::inserted(key));
        if next.is_none() {
            *lane.get_mut(&mut entry.tails) = Some(Node::inserted(key));
        }
        (owner, next)
    }

    pub(in crate::depot::queue::group) fn detach(
        &mut self,
        owner: &Node<Tag>,
        lane: Index<LANES>,
        next: Option<Node<group::EntryTag>>,
    ) {
        let entry = self.get(owner);
        if next.is_some()
            || entry
                .heads
                .iter()
                .enumerate()
                .any(|(index, head)| index != lane.index() && head.is_some())
        {
            self.get_mut(owner).detach(lane, next);
            return;
        }
        self.last(owner);
    }

    pub(in crate::depot::queue::group) fn prune(&mut self, owner: &Node<Tag>) {
        if self.get(owner).heads.iter().all(Option::is_none) {
            self.last(owner);
        }
    }

    pub(in crate::depot::queue::group) fn prune_at(
        &mut self,
        owner: &Node<Tag>,
        branch: Option<Place>,
    ) {
        let entry = self.get(owner);
        if entry.heads.iter().all(Option::is_none) {
            self.remove(owner, branch);
        }
    }

    fn last(&mut self, owner: &Node<Tag>) {
        let key = self.get(owner).key;
        // SAFETY: the retained owner keeps this tree's root initialized.
        let (_, branch) = unsafe { self.root.assume_init_ref() }.leaf(&self.branches, key);
        self.remove(owner, branch);
    }
}

const _: () = {
    assert!(mem::size_of::<Root<'static, 1>>() == mem::size_of::<&mut Link>());
    assert!(mem::size_of::<Entry<1>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Entry<2>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Place>>() == 2 * mem::size_of::<u32>());
    assert!(mem::size_of::<Binding>() <= 4 * mem::size_of::<u32>());
    assert!(mem::size_of::<Result<Binding, Error<1>>>() <= 2 * mem::size_of::<usize>());
};

/// Radix nodes and branches share the same admitted lane capacity.
type Entries<const N: usize> =
    slab::Slab<Entry<N>, Tag, { u32::MAX }, links::Hook, 0, capacity::Count<N>>;
type Branches<const N: usize> =
    slab::Slab<Branch, BranchTag, { u32::MAX }, links::Hook, 0, capacity::Count<N>>;

impl Link {
    fn leaf<'a, const LANES: usize>(
        &'a self,
        branches: &'a Branches<LANES>,
        key: u64,
    ) -> (&'a Node<Tag>, Option<Place>) {
        let mut node = match self {
            Self::Owner(owner) => return (owner, None),
            Self::Branch(node) => node,
        };
        let mut parent = None;
        loop {
            let branch: &Branch = node.bind(branches);
            match branch.child(key) {
                Self::Owner(owner) => return (owner, Some((node.index(), parent))),
                Self::Branch(child) => {
                    parent = Some(node.index());
                    node = child;
                }
            }
        }
    }

    fn edge<'a, const LANES: usize>(
        &'a mut self,
        branches: &'a mut Branches<LANES>,
        parent: Option<links::Index>,
        key: u64,
    ) -> &'a mut Self {
        match parent {
            Some(index) => Node::<BranchTag>::new(index)
                .bind(branches)
                .into_mut()
                .child_mut(key),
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

    pub(in crate::depot::queue::group) fn inserted(
        key: key::Handle<Tag, { u32::MAX }, links::Index>,
    ) -> Self {
        Self::new(key.index())
    }

    pub(in crate::depot::queue::group) fn bind<T, H, const N: usize, C, S>(
        &self,
        source: S,
    ) -> S::Output
    where
        H: crate::depot::raw::IndexedHook,
        C: crate::depot::raw::Count,
        S: ops::Deref<Target = slab::Slab<T, Tag, { u32::MAX }, H, N, C>>
            + crate::depot::raw::Project<links::Index, H>,
    {
        // SAFETY: only the ledger owning both this affine link and its allocation
        // can borrow Node. Unlinking consumes the link before retiring its slot.
        unsafe { source.project(self.0) }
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
