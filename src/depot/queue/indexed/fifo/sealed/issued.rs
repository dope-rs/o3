use crate::{
    alloc,
    depot::{
        self,
        array::{Index, copy},
        capacity,
        queue::{
            At,
            indexed::{
                fifo::sealed::{
                    batch,
                    groups::{GroupError, Groups, Layout},
                },
                planes,
            },
            links, tagged,
        },
    },
    mem,
};
use std::iter;

type Node<T, const N: usize, H> = planes::Node<mem::raw::Storage<T, (u32, H)>, N>;

pub(super) struct View<'a, T, const N: usize, H>(pub(super) &'a [Node<T, N, H>], pub(super) usize);

unsafe impl<T, const N: usize, H> depot::raw::Hooks for View<'_, T, N, H> {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        &links::Index::resolve(unsafe { At::new(self.0, index) }).hooks[self.1]
    }
}

pub struct Issued<T, const Q: usize, const N: usize, G: Layout = ()> {
    pub(super) issued: Vec<Node<T, N, G::Fields>>,
    queues: [links::raw::Chain<u32>; Q],
    free: links::raw::Chain,
    groups: G,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Front(Option<links::Index>);

pub struct Resident<'a, T, const Q: usize, const N: usize, G: Layout = (), const LIVE: bool = true>
{
    rows: &'a mut Issued<T, Q, N, G>,
    index: links::Index,
}

pub struct Member<'a, T, const Q: usize, const N: usize, const P: usize, G: Layout = ()> {
    pub(super) rows: &'a mut Issued<T, Q, N, G>,
    pub(super) index: links::Index,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Membership {
    Linked,
    Detached,
}

impl<T, const Q: usize, const N: usize> Issued<T, Q, N> {
    pub fn try_new<const MAX: usize>(count: capacity::Limit<MAX>) -> Result<Self, alloc::Error> {
        Ok(Self::new(alloc::Global.try_vec(count.get())?, ()))
    }
}

impl<T, const Q: usize, const N: usize, const R: usize> Issued<T, Q, N, Groups<R>> {
    pub fn try_grouped<const M: usize, const MAX: usize>(
        count: capacity::Limit<MAX>,
    ) -> Result<Self, GroupError> {
        let rows = alloc::Global
            .try_vec(count.get())
            .map_err(GroupError::Rows)?;
        let groups = Groups::try_new::<M, MAX>(count).map_err(GroupError::Heads)?;
        Ok(Self::new(rows, groups))
    }

    pub fn bucket(&self, hash: u64) -> impl Iterator<Item = (links::Index, u32, Index<R>, &T)> {
        let lane = self.groups.lane(hash);
        let mut next = unsafe { self.groups.0.get_unchecked(lane.get()) }.first();
        iter::from_fn(move || {
            let (index, ordinal) = unsafe { Groups::split(next?) };
            let value = &unsafe { self.node(index) }.value;
            let (epoch, hooks) = value.metadata();
            next = unsafe { ordinal.get(hooks).next_in(lane.endpoint()) };
            Some((index, *epoch, ordinal, unsafe { value.project() }))
        })
    }
}

unsafe impl<T, const Q: usize, const N: usize, G: Layout> depot::raw::TagStore
    for Issued<T, Q, N, G>
{
    type Head = links::raw::List;
    type Heads = [links::raw::List];

    fn heads(&self) -> &Self::Heads {
        self.groups.heads()
    }

    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        let (row, ordinal) = G::parts(index);
        let hooks = &unsafe { self.node(row) }.value.metadata().1;
        unsafe { hooks.as_ref().get_unchecked(ordinal) }
    }
}

impl<T, const Q: usize, const N: usize, G: Layout> Issued<T, Q, N, G> {
    fn new(issued: Vec<Node<T, N, G::Fields>>, groups: G) -> Self {
        const { assert!(N == Q + 1 && Q != 0) };
        Self {
            issued,
            queues: alloc::Blank::BLANK,
            free: links::raw::Chain::new(),
            groups,
        }
    }

    pub fn len(&self) -> usize {
        self.issued.len()
    }

    pub fn is_empty(&self) -> bool {
        self.issued.is_empty()
    }

    pub const fn state(&self) -> &[links::raw::Chain<u32>; Q] {
        &self.queues
    }

    pub fn front(&self) -> Option<Front> {
        if self.issued.len() < self.issued.capacity() {
            Some(Front(None))
        } else {
            self.free.first().map(|index| Front(Some(index)))
        }
    }

    pub fn reserve(&mut self, front: Front) -> Option<Resident<'_, T, Q, N, G, false>> {
        if self.front()? != front {
            return None;
        }
        let index = if let Some(index) = front.0 {
            let view = View(&self.issued, Q);
            unsafe { depot::raw::Hooks::detach::<true>(&view, &self.free, index) }.idle();
            unsafe { self.node_mut(index) }.value.metadata_mut().0 += 1;
            index
        } else {
            let index = links::Index::ordinal(self.issued.len());
            let value = mem::raw::Storage::new((0, G::fields(index)));
            self.issued.push(planes::Node::new(index, value));
            index
        };
        Some(Resident { rows: self, index })
    }

    pub fn get(&self, index: links::Index) -> Option<(u32, &T)> {
        let row = &self.issued.get(index.get())?.value;
        Some((row.metadata().0, row.get()?))
    }

    pub fn get_mut(&mut self, index: links::Index) -> Option<(u32, &mut T)> {
        let row = &mut self.issued.get_mut(index.get())?.value;
        Some((row.metadata().0, row.get_mut()?))
    }

    pub fn scan(
        &self,
        start: u32,
        end: u32,
    ) -> impl Iterator<Item = Option<(links::Index, u32, &T)>> {
        let end = end.min(self.issued.len() as u32);
        links::Index::positions(start..end).map(|index| {
            let row = &unsafe { self.node(index) }.value;
            Some((index, row.metadata().0, row.get()?))
        })
    }

    pub fn resident(&mut self, index: links::Index) -> Option<Resident<'_, T, Q, N, G>> {
        self.issued.get(index.get())?.value.get()?;
        Some(Resident { rows: self, index })
    }

    pub fn head<const P: usize>(&mut self) -> Option<Member<'_, T, Q, N, P, G>> {
        const { assert!(P < Q) };
        let index = self.queues[P].first()?;
        Some(Member { rows: self, index })
    }

    pub(super) unsafe fn node(&self, index: links::Index) -> &Node<T, N, G::Fields> {
        links::Index::resolve(unsafe { At::new(&self.issued, index) })
    }

    pub(super) unsafe fn node_mut(&mut self, index: links::Index) -> &mut Node<T, N, G::Fields> {
        unsafe { self.issued.get_unchecked_mut(index.get()) }
    }
}

impl<T, const Q: usize, const N: usize, G: Layout, const LIVE: bool>
    Resident<'_, T, Q, N, G, LIVE>
{
    fn node(&self) -> &Node<T, N, G::Fields> {
        unsafe { self.rows.node(self.index) }
    }

    pub const fn index(&self) -> links::Index {
        self.index
    }

    pub fn epoch(&self) -> u32 {
        self.node().value.metadata().0
    }
}

impl<'a, T, const Q: usize, const N: usize, G: Layout> Resident<'a, T, Q, N, G, false> {
    pub fn insert(self, value: T) -> Resident<'a, T, Q, N, G> {
        let Self { rows, index } = self;
        unsafe { rows.node_mut(index).value.vacancy() }.insert(value);
        Resident { rows, index }
    }

    pub fn release(self) {
        if self.epoch() != u32::MAX {
            let view = View(&self.rows.issued, Q);
            unsafe { depot::raw::Hooks::chain_push(&view, &self.rows.free, self.index) };
        }
    }
}

impl<T, const Q: usize, const N: usize, const R: usize> Resident<'_, T, Q, N, Groups<R>> {
    pub fn replace(&mut self, ordinal: Index<R>, hash: Option<u64>) {
        let hook = ordinal.get(&self.node().value.metadata().1);
        let index = self.detach(hook, ordinal.index());
        if let Some(hash) = hash {
            let lane = self.rows.groups.lane(hash);
            unsafe { hook.push::<true, _>(self.rows, lane.endpoint(), index) };
        }
    }
}

impl<T, const Q: usize, const N: usize, G: Layout> Resident<'_, T, Q, N, G> {
    pub fn entries(&self) -> &Issued<T, Q, N, G> {
        self.rows
    }

    fn detach(&self, hook: &tagged::raw::Hook, ordinal: usize) -> links::Index {
        let index = unsafe { links::Index::new_usize(G::join(self.index, ordinal)) };
        if hook.is_linked(index) {
            unsafe { hook.unlink(self.rows, index) };
        }
        index
    }

    pub fn get(&self) -> &T {
        unsafe { self.node().value.project() }
    }

    pub fn get_mut(&mut self) -> &mut T {
        unsafe { self.rows.node_mut(self.index).value.project_mut() }
    }

    fn hook<const P: usize>(&self) -> &links::Hook {
        const { assert!(P < Q) };
        &self.node().hooks[P]
    }

    pub fn is_linked<const P: usize>(&self) -> bool {
        self.index.is_linked(self.hook::<P>())
    }

    fn change<const P: usize>(&self, next: bool) -> Option<&links::Hook> {
        let hook = self.hook::<P>();
        let view = View(&self.rows.issued, P);
        let queue = &self.rows.queues[P];
        if self.index.is_linked(hook) {
            if !next {
                unsafe { queue.unlink::<false>(&view, self.index, hook) };
            }
            Some(hook)
        } else {
            if next {
                unsafe { queue.link_back::<0, _>(&view, self.index, hook) };
            }
            None
        }
    }

    pub fn sync<const P: usize>(&self, next: bool) -> Membership {
        match self.change::<P>(next) {
            Some(_) => Membership::Linked,
            None => Membership::Detached,
        }
    }

    pub fn rotate<const P: usize>(&self) -> Membership {
        let Some(hook) = self.change::<P>(true) else {
            return Membership::Detached;
        };
        let view = View(&self.rows.issued, P);
        unsafe { self.rows.queues[P].rotate::<0, _>(&view, self.index, hook, false) };
        Membership::Linked
    }

    pub fn retire(self) {
        for (ordinal, hook) in self.node().value.metadata().1.as_ref().iter().enumerate() {
            self.detach(hook, ordinal);
        }
        let Self { rows, index } = self;
        let node = unsafe { rows.node(index) };
        for (lane, queue) in rows.queues.iter().enumerate() {
            let hook = &node.hooks[lane];
            if index.is_linked(hook) {
                unsafe { queue.unlink::<false>(&View(&rows.issued, lane), index, hook) };
            }
        }
        unsafe { rows.node_mut(index).value.occupy() }.clear();
        Resident { rows, index }.release();
    }
}

impl<'a, T, const Q: usize, const N: usize, const P: usize, G: Layout> Member<'a, T, Q, N, P, G> {
    pub fn get(&self) -> &T {
        unsafe { self.rows.node(self.index).value.project() }
    }

    pub fn pop_resident(self) -> Resident<'a, T, Q, N, G> {
        let Self { rows, index } = self;
        let view = View(&rows.issued, P);
        unsafe { depot::raw::Hooks::detach::<true>(&view, &rows.queues[P], index) }.idle();
        Resident { rows, index }
    }

    pub fn pop(self) -> (links::Index, u32, &'a mut T) {
        let Resident { rows, index } = self.pop_resident();
        let row = &mut unsafe { rows.node_mut(index) }.value;
        (index, row.metadata().0, unsafe { row.project_mut() })
    }

    pub fn batch<'g, M: Copy, const K: usize>(
        self,
        picks: &'g mut copy::Vec<(links::Index, M), K>,
        payload: M,
    ) -> batch::Batch<'a, 'g, T, M, Q, N, P, K, G>
    where
        'a: 'g,
    {
        batch::Batch::new(self, picks, payload)
    }
}
