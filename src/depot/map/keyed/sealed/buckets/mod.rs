use std::{cell::Cell, num::NonZero};

use crate::{
    alloc,
    base::num::Step,
    depot::{
        arena::slab::external::Key,
        array,
        capacity::{Count, Reason},
        map::keyed::{
            Growth, Sealed, Selected,
            sealed::{compact::Compact, rows::Rows},
        },
        queue::{indexed::planes, links, tagged},
    },
};

pub(in crate::depot::map::keyed) mod entries;
pub(in crate::depot::map::keyed) mod groups;

use entries::{Dispatch, Reservation};

pub struct Record<T, K, const A: usize> {
    node: planes::Node<T, A>,
    route: K,
    hook: tagged::raw::Hook,
}

impl<T, K, const A: usize> Record<T, K, A> {
    fn new(at: links::Index, value: T, route: K) -> Self {
        Self {
            node: planes::Node::new(at, value),
            route,
            hook: tagged::raw::Hook::new(at),
        }
    }
}

struct Heads<const N: usize, const A: usize> {
    lanes: [links::raw::Chain; N],
    order: [links::raw::Chain; A],
}

impl<const N: usize, const A: usize> Heads<N, A> {
    const fn new() -> Self {
        const { assert!(N > 0 && N <= u8::MAX as usize && A <= 1) };
        Self {
            lanes: [const { links::raw::Chain::new() }; N],
            order: [const { links::raw::Chain::new() }; A],
        }
    }

    fn end<const BACK: bool>(&self, lane: array::Index<N>) -> Option<links::Index> {
        let head = lane.get(&self.lanes);
        if BACK { head.last() } else { head.first() }
    }
}

#[derive(Clone, Copy)]
struct Root<'a, const N: usize, const A: usize> {
    heads: &'a Heads<N, A>,
    cursor: &'a Cell<Option<links::Index>>,
}

struct Bucket<const N: usize, const A: usize> {
    heads: Heads<N, A>,
    cursor: Cell<Option<links::Index>>,
}

impl<const N: usize, const A: usize> Bucket<N, A> {
    const fn new() -> Self {
        Self {
            heads: Heads::new(),
            cursor: Cell::new(None),
        }
    }

    fn root(&self) -> Root<'_, N, A> {
        Root {
            heads: &self.heads,
            cursor: &self.cursor,
        }
    }
}

pub trait Route<const B: usize>: Sealed + Copy {
    fn root(self) -> array::Index<B>;
}

impl Route<1> for () {
    fn root(self) -> array::Index<1> {
        array::Index::at::<0>()
    }
}

impl<const B: usize> Route<B> for array::Index<B> {
    fn root(self) -> Self {
        self
    }
}

type Store<T, G, Tag, K, const A: usize> = Compact<Record<T, K, A>, G, Tag>;

type GrowthPlan<'a, T, G, Tag, K, const A: usize> = Option<Growth<'a, Record<T, K, A>, G, Tag>>;

pub struct Buckets<
    T,
    G: Step,
    Tag,
    const N: usize,
    const B: usize,
    const A: usize,
    K = array::Index<B>,
> {
    rows: Store<T, G, Tag, K, A>,
    roots: [Bucket<N, A>; B],
}

impl<T, G: Step, Tag, const N: usize, const B: usize, const A: usize, K: Route<B>>
    Buckets<T, G, Tag, N, B, A, K>
{
    pub const SLOT_SIZE: usize = Store::<T, G, Tag, K, A>::SLOT_SIZE;

    const fn new(rows: Store<T, G, Tag, K, A>) -> Self {
        const { assert!(B > 0 && B <= u8::MAX as usize) };
        Self {
            rows,
            roots: [const { Bucket::new() }; B],
        }
    }

    pub const fn empty() -> Self {
        Self::new(Compact::empty())
    }

    pub fn try_new(limit: u16) -> Result<Self, alloc::Error> {
        Ok(Self::new(Compact::try_new(Count::new(u32::from(limit)))?))
    }

    pub const fn capacity(&self) -> Count {
        self.rows.capacity()
    }

    pub const fn available(&self) -> Count {
        self.rows.available()
    }

    pub fn try_grow(
        &mut self,
        added: Count,
        limit: u16,
        floor: NonZero<u32>,
    ) -> Result<GrowthPlan<'_, T, G, Tag, K, A>, Reason> {
        self.rows
            .try_grow(added, Count::new(u32::from(limit)), floor)
    }

    pub fn get(&self, key: Key<G, Tag>) -> Option<Preview<'_, T, G, Tag, K, N, A>> {
        let (at, _) = self.rows.get(key)?;
        Some(Preview {
            rows: &self.rows,
            at,
        })
    }

    pub fn end<const BACK: bool>(
        &self,
        route: K,
        lane: array::Index<N>,
    ) -> Option<Preview<'_, T, G, Tag, K, N, A>> {
        let at = route.root().get(&self.roots).heads.end::<BACK>(lane)?;
        Some(Preview {
            rows: &self.rows,
            at,
        })
    }

    pub fn end_mut<const BACK: bool>(
        &mut self,
        route: K,
        lane: array::Index<N>,
    ) -> Result<Dispatch<'_, T, G, Tag, K, N, A>, &mut Self> {
        let index = route.root();
        let Some(at) = index.get(&self.roots).heads.end::<BACK>(lane) else {
            return Err(self);
        };
        Ok(Dispatch {
            rows: &mut self.rows,
            root: index.get(&self.roots).root(),
            at,
        })
    }

    pub fn arm(&mut self, route: K, lane: array::Index<N>) {
        let root = route.root().get(&self.roots);
        root.cursor.set(root.heads.end::<false>(lane));
    }

    pub fn probe_mut(&mut self, route: K) -> Option<Dispatch<'_, T, G, Tag, K, N, A>> {
        let root = route.root().get(&self.roots).root();
        let at = root.cursor.get()?;
        Some(Dispatch {
            rows: &mut self.rows,
            root,
            at,
        })
    }

    pub fn probe(&self, route: K) -> Option<Preview<'_, T, G, Tag, K, N, A>> {
        let at = route.root().get(&self.roots).cursor.get()?;
        Some(Preview {
            rows: &self.rows,
            at,
        })
    }

    pub fn occupied(
        &mut self,
        key: Key<G, Tag>,
    ) -> Result<Dispatch<'_, T, G, Tag, K, N, A>, &mut Self> {
        let Some((at, row)) = self.rows.get(key) else {
            return Err(self);
        };
        let root = row.route.root().get(&self.roots).root();
        Ok(Dispatch {
            rows: &mut self.rows,
            root,
            at,
        })
    }

    pub fn vacant(&mut self, route: K) -> Option<Reservation<'_, T, G, Tag, K, N, A>> {
        Some(Reservation {
            slot: self.rows.rows.probe()?,
            rows: &mut self.rows,
            root: route.root().get(&self.roots).root(),
            route,
        })
    }
}

impl<T, G: Step, Tag, const N: usize, const B: usize, K: Route<B>> Buckets<T, G, Tag, N, B, 1, K> {
    pub fn clear(&mut self, route: K)
    where
        T: Copy,
    {
        let root = route.root().get_mut(&mut self.roots);
        let mut head = root.heads.order[0].first();
        *root = Bucket::new();
        while let Some(at) = head {
            let row = Rows::project(Selected(&self.rows.rows, at)).1;
            head = row.node.hooks[0].next_index();
            Rows::discard(Selected(&mut self.rows.rows, at));
        }
    }

    pub fn head(&mut self, route: K) -> Option<Dispatch<'_, T, G, Tag, K, N, 1>> {
        let root = route.root().get(&self.roots).root();
        let at = root.heads.order[0].first()?;
        Some(Dispatch {
            rows: &mut self.rows,
            root,
            at,
        })
    }
}

pub struct Preview<'a, T, G: Step, Tag, K, const N: usize, const A: usize> {
    rows: &'a Store<T, G, Tag, K, A>,
    at: links::Index,
}

impl<'a, T, G: Step, Tag, K: Copy, const N: usize, const A: usize> Preview<'a, T, G, Tag, K, N, A> {
    fn row(&self) -> &'a Record<T, K, A> {
        Rows::project(Selected(&self.rows.rows, self.at)).1
    }

    pub fn key(&self) -> Key<G, Tag> {
        self.rows.key_at(self.at)
    }

    pub fn index(&self) -> links::Index {
        self.at
    }

    pub fn route(&self) -> K {
        self.row().route
    }

    pub fn get(&self) -> &'a T {
        &self.row().node.value
    }

    pub fn is_linked(&self) -> bool {
        self.row().hook.is_linked(self.at)
    }

    pub fn adjacent<const BACK: bool>(&self) -> Option<Self> {
        let at = self.row().hook.adjacent::<BACK>(N)?;
        if BACK && at == self.at {
            return None;
        }
        Some(Self {
            rows: self.rows,
            at,
        })
    }
}
