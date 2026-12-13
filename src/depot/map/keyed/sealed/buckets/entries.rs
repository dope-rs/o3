use crate::{
    base::num::Step,
    depot::{
        self,
        arena::slab::external::Key,
        array,
        map::keyed::{
            Selected, Vacant,
            sealed::{
                buckets::{Heads, Preview, Record, Root, Seed, Store},
                rows::Rows,
            },
        },
        queue::{links, tagged},
    },
};

pub(super) trait Linked<const A: usize> {
    type Value;
    type Route;
    fn record(&self) -> &Record<Self::Value, Self::Route, A>;
}

impl<T, K, const A: usize> Linked<A> for Record<T, K, A> {
    type Value = T;
    type Route = K;
    fn record(&self) -> &Self {
        self
    }
}

pub(super) struct Plane<'a, R, G: Step, const N: usize, const A: usize> {
    pub(super) rows: &'a Rows<R, G>,
    pub(super) heads: &'a Heads<N, A>,
}

impl<R: Linked<A>, G: Step, const N: usize, const A: usize> Plane<'_, R, G, N, A> {
    fn row(&self, at: links::Index) -> &Record<R::Value, R::Route, A> {
        Rows::project(Selected(self.rows, at)).1.record()
    }

    fn order(&self, at: links::Index) -> &links::Hook {
        match self.row(at).node.hooks.first() {
            Some(hook) => hook,
            None => unreachable!("order"),
        }
    }

    pub(super) fn publish(&self, at: links::Index, lane: Option<array::Index<N>>) {
        if let Some(chain) = self.heads.order.first() {
            unsafe { depot::raw::Hooks::chain_push(self, chain, at) };
        }
        if let Some(lane) = lane {
            self.push(at, lane);
        }
    }

    pub(super) fn push(&self, at: links::Index, lane: array::Index<N>) {
        let end = links::Index::from(lane.position()).endpoint();
        unsafe { self.row(at).hook.push::<false, _>(self, end, at) };
    }

    pub(super) fn detach(&self, at: links::Index, idle: bool) -> Option<&R::Route> {
        let row = self.row(at);
        let hook = &row.hook;
        if !hook.is_linked(at) {
            return None;
        }
        if idle {
            unsafe { hook.unlink(self, at) };
        } else {
            unsafe { hook.bypass(self) };
        }
        Some(&row.route)
    }

    pub(super) fn unlink(&self, at: links::Index) -> Option<links::Index> {
        self.detach(at, false);
        let chain = self.heads.order.first()?;
        let hook = self.order(at);
        let next = hook.next_index();
        unsafe { hook.unlink::<0, _, _>(chain, self) };
        next
    }
}

unsafe impl<R: Linked<A>, G: Step, const N: usize, const A: usize> depot::raw::TagStore
    for Plane<'_, R, G, N, A>
{
    type Head = links::raw::Chain;
    type Heads = [Self::Head; N];

    fn heads(&self) -> &Self::Heads {
        &self.heads.lanes
    }

    unsafe fn hook(&self, at: links::Index) -> &tagged::raw::Hook {
        &self.row(at).hook
    }
}

unsafe impl<R: Linked<A>, G: Step, const N: usize, const A: usize> depot::raw::Hooks
    for Plane<'_, R, G, N, A>
{
    unsafe fn hook_raw(&self, at: links::Index) -> &links::Hook {
        self.order(at)
    }
}

pub struct Reservation<'a, T, G: Step, Tag, K, const N: usize, const A: usize> {
    pub(super) slot: Vacant<'a, Record<T, K, A>, G, Tag>,
    pub(super) root: Root<'a, N, A>,
    pub(super) route: K,
}

impl<'a, T, G: Step, Tag, K: Copy, const N: usize, const A: usize>
    Reservation<'a, T, G, Tag, K, N, A>
{
    pub fn index(&self) -> links::Index {
        self.slot.index()
    }

    pub fn insert(
        self,
        value: T,
        lane: Option<array::Index<N>>,
    ) -> Dispatch<'a, T, G, Tag, K, N, A> {
        let row = self.slot.insert(Seed(value, self.route));
        let at = row.index();
        let entry = Dispatch {
            rows: row.release(),
            root: self.root,
            at,
        };
        entry.plane().publish(at, lane);
        entry
    }
}

pub struct Dispatch<'a, T, G: Step, Tag, K, const N: usize, const A: usize> {
    pub(super) rows: &'a mut Store<T, G, Tag, K, A>,
    pub(super) root: Root<'a, N, A>,
    pub(super) at: links::Index,
}

impl<'a, T, G: Step, Tag, K: Copy, const N: usize, const A: usize>
    Dispatch<'a, T, G, Tag, K, N, A>
{
    fn plane(&self) -> Plane<'_, Record<T, K, A>, G, N, A> {
        Plane {
            rows: &self.rows.rows,
            heads: self.root.heads,
        }
    }

    pub fn view(&self) -> Preview<'_, T, G, Tag, K, N, A> {
        Preview {
            rows: self.rows,
            at: self.at,
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        &mut Rows::update(Selected(&mut self.rows.rows, self.at))
            .node
            .value
    }

    pub fn is_empty(&self, lane: array::Index<N>) -> bool {
        lane.get(&self.root.heads.lanes).is_empty()
    }

    pub fn advance(&mut self) {
        self.root
            .cursor
            .set(self.view().row().hook.adjacent::<false>(N));
    }

    fn moving(&self) -> Plane<'_, Record<T, K, A>, G, N, A> {
        let plane = self.plane();
        if self.root.cursor.get() == Some(self.at) {
            self.root
                .cursor
                .set(plane.row(self.at).hook.adjacent::<false>(N));
        }
        plane
    }

    pub fn transfer(&mut self, lane: array::Index<N>) {
        let plane = self.moving();
        plane.detach(self.at, false);
        plane.push(self.at, lane);
    }

    pub fn detach(&mut self) -> Option<K> {
        self.moving().detach(self.at, true).copied()
    }

    pub fn remove(self) -> T {
        self.moving().unlink(self.at);
        Rows::take(Selected(&mut self.rows.rows, self.at))
            .node
            .value
    }

    pub fn discard(self) {
        self.moving().unlink(self.at);
        Rows::discard(Selected(&mut self.rows.rows, self.at));
    }
}

impl<'a, T, G: Step, Tag, K: Copy, const N: usize> Dispatch<'a, T, G, Tag, K, N, 1> {
    pub fn discard_next(mut self) -> Option<Self> {
        let next = self.moving().unlink(self.at);
        Rows::discard(Selected(&mut self.rows.rows, self.at));
        self.at = next?;
        Some(self)
    }

    pub fn split(self) -> Result<Split<'a, T, G, Tag, K, N>, Self> {
        let route = self.view().route();
        let slot = match self.rows.reserve() {
            Ok(slot) => slot,
            Err(rows) => {
                return Err(Self {
                    rows,
                    root: self.root,
                    at: self.at,
                });
            }
        };
        Ok(Split {
            slot,
            root: self.root,
            route,
            at: self.at,
        })
    }
}

pub struct Split<'a, T, G: Step, Tag, K, const N: usize> {
    slot: Vacant<'a, Record<T, K, 1>, G, Tag>,
    root: Root<'a, N, 1>,
    route: K,
    at: links::Index,
}

impl<'a, T, G: Step, Tag, K: Copy, const N: usize> Split<'a, T, G, Tag, K, N> {
    pub fn insert(
        self,
        value: T,
        lane: array::Index<N>,
    ) -> (Dispatch<'a, T, G, Tag, K, N, 1>, Key<G, Tag>) {
        let row = self.slot.insert(Seed(value, self.route));
        let key = row.key();
        let new = row.index();
        let entry = Dispatch {
            rows: row.release(),
            root: self.root,
            at: self.at,
        };
        let plane = entry.plane();
        let left = plane.order(self.at);
        let link = plane.order(new);
        link.previous.set(self.at.raw());
        link.next.set(left.next.replace(new.raw()));
        if let Some(next) = link.next_index() {
            plane.order(next).previous.set(new.raw());
        } else {
            self.root.heads.order[0].set_last(Some(new));
        }
        plane.push(new, lane);
        (entry, key)
    }
}
