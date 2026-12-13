use std::{mem, num::NonZero};

use crate::depot::{
    self,
    arena::slab::{external::Key, key},
    array,
    capacity::{Count, Reason},
    map::keyed::{
        Compact, Selected,
        sealed::{
            buckets::{
                Heads, Record, Seed,
                entries::{Linked, Plane},
            },
            rows::Rows,
        },
    },
    queue::{indexed::planes, links},
};

mod track;
pub use track::Track;

type Epoch = key::Generation<{ u32::MAX }>;
type Parent<A> = key::Handle<A, { u32::MAX }, links::Index>;
type Parents<P, A> = Compact<planes::Node<Body<P>, 2>, Epoch, A>;
type Nodes<T, A, B, Q> = Compact<Member<T, A, Q>, Epoch, B>;
type Keys<A, B> = (key::Handle<A>, key::Handle<B>);
type Lanes<'a, T, A, Q> = Plane<'a, Member<T, A, Q>, Epoch, 2, 1>;

const FIRST: array::Index<2> = array::Index::at::<0>();
const SECOND: array::Index<2> = array::Index::at::<1>();

struct Run<P> {
    value: P,
    queues: Heads<2, 1>,
}

enum Body<P> {
    One(links::Index),
    Live(Run<P>),
    Retired(Run<P>),
}

impl<P> Body<P> {
    fn run(&self) -> Option<&Run<P>> {
        match self {
            Self::One(_) => None,
            Self::Live(run) | Self::Retired(run) => Some(run),
        }
    }
}

enum Place<A, Q> {
    One(Parent<A>, Q),
    Linked(Record<(), links::Index, 1>),
}

struct Member<T, A, Q> {
    value: T,
    place: Place<A, Q>,
}

impl<T, A, Q> Linked<1> for Member<T, A, Q> {
    type Value = ();
    type Route = links::Index;

    fn record(&self) -> &Record<(), links::Index, 1> {
        let Place::Linked(record) = &self.place else {
            unreachable!("linked")
        };
        record
    }
}

unsafe impl<P, A, const I: usize> depot::raw::Hooks<I> for Parents<P, A> {
    unsafe fn hook_raw(&self, at: links::Index) -> &links::Hook {
        let row = Rows::project(Selected(&self.rows, at)).1;
        &row.hooks[I % 2]
    }
}

pub struct Grouped<P, T, A, B, Q> {
    groups: Parents<P, A>,
    nodes: Nodes<T, A, B, Q>,
    work: [links::raw::Chain; 3],
    probe: Option<track::Position>,
    limit: u16,
}

fn key_for<T, Tag>(table: &Compact<T, Epoch, Tag>, at: links::Index) -> key::Handle<Tag> {
    key::Handle::new(at.raw(), table.key_at(at).generation())
}

fn room<T, Tag>(limit: u16, table: &Compact<T, Epoch, Tag>) -> usize {
    usize::from(limit) - (table.capacity().get() - table.available().get())
}

impl<P, T, A, B, Q: Copy> Grouped<P, T, A, B, Q> {
    pub const GROUP_SIZE: usize = Parents::<P, A>::SLOT_SIZE;
    pub const NODE_SIZE: usize = Nodes::<T, A, B, Q>::SLOT_SIZE;

    pub const fn new(limit: u16) -> Self {
        Self {
            groups: Compact::empty(),
            nodes: Compact::empty(),
            work: [const { links::raw::Chain::new() }; 3],
            probe: None,
            limit,
        }
    }

    pub fn group_room(&self) -> usize {
        room(self.limit, &self.groups)
    }

    pub fn node_room(&self) -> usize {
        room(self.limit, &self.nodes)
    }

    pub fn resident(&self) -> usize {
        self.groups.capacity().get() * Self::GROUP_SIZE
            + self.nodes.capacity().get() * Self::NODE_SIZE
    }

    pub fn try_grow(&mut self, added: Count, floor: NonZero<u32>) -> Result<(), Reason> {
        let limit = Count::new(u32::from(self.limit));
        let groups = self.groups.try_grow(added, limit, floor)?;
        let nodes = self.nodes.try_grow(added, limit, floor)?;
        if let Some(plan) = groups {
            plan.commit();
        }
        if let Some(plan) = nodes {
            plan.commit();
        }
        Ok(())
    }

    fn parent(&self, at: links::Index) -> &planes::Node<Body<P>, 2> {
        Rows::project(Selected(&self.groups.rows, at)).1
    }

    fn child(&self, at: links::Index) -> &Member<T, A, Q> {
        Rows::project(Selected(&self.nodes.rows, at)).1
    }

    fn payload(&self, node: links::Index) -> Result<&P, Q> {
        match &self.child(node).place {
            Place::One(_, owner) => Err(*owner),
            Place::Linked(row) => match self.parent(row.route).value.run() {
                Some(run) => Ok(&run.value),
                None => unreachable!("run"),
            },
        }
    }

    pub fn group(&mut self, key: key::Handle<A>) -> Result<Group<'_, P, T, A, B, Q>, &mut Self> {
        let Some((at, _)) = self.groups.get(Key::new(key.index(), key.generation())) else {
            return Err(self);
        };
        Ok(Group { owner: self, at })
    }

    pub fn insert(&mut self, owner: Q, value: T) -> Result<Keys<A, B>, (Q, T)> {
        let (Some(parent), Some(node)) = (self.groups.rows.probe(), self.nodes.rows.probe()) else {
            return Err((owner, value));
        };
        let at = parent.index();
        let entry = planes::Node::new(at, Body::One(node.index()));
        unsafe { self.work[1].link_back::<1, _>(&self.groups, at, &entry.hooks[1]) };
        parent.store(&mut self.groups.rows, (), entry);
        let key = key_for(&self.groups, at);
        let place = Place::One(key::Handle::new(at, key.generation()), owner);
        let index = node.store(&mut self.nodes.rows, (), Member { value, place });
        Ok((key, key_for(&self.nodes, index)))
    }

    pub fn select(&mut self, key: key::Handle<B>) -> Option<Pair<'_, P, T, A, B, Q>> {
        let (at, row) = self.nodes.get(Key::new(key.index(), key.generation()))?;
        let group = match &row.place {
            Place::One(anchor, _) => anchor.index(),
            Place::Linked(record) => record.route,
        };
        Some(Pair {
            group: Group {
                owner: self,
                at: group,
            },
            at,
        })
    }

    pub fn reclaim(&mut self) -> Option<Group<'_, P, T, A, B, Q>> {
        let at = self.work[2].first()?;
        Some(Group { owner: self, at })
    }

    pub fn arm(&mut self) {
        self.probe = self.first::<true>().map(|track| track.pos);
    }

    pub fn probe(&self) -> Option<Track<'_, P, T, A, B, true, Q>> {
        Some(Track {
            owner: self,
            pos: self.probe?,
        })
    }

    pub fn first<const PROBE: bool>(&self) -> Option<Track<'_, P, T, A, B, PROBE, Q>> {
        let group = self.work[usize::from(PROBE)].first()?;
        Some(Track {
            owner: self,
            pos: Track::<_, _, _, _, PROBE, _>::first_at(self, group)?,
        })
    }
}

pub struct Group<'a, P, T, A, B, Q> {
    owner: &'a mut Grouped<P, T, A, B, Q>,
    at: links::Index,
}

impl<'a, P, T, A, B, Q: Copy> Group<'a, P, T, A, B, Q> {
    fn body(&self) -> &Body<P> {
        &self.owner.parent(self.at).value
    }

    fn body_mut(&mut self) -> &mut Body<P> {
        &mut Rows::update(Selected(&mut self.owner.groups.rows, self.at)).value
    }

    fn plane(&self) -> Lanes<'_, T, A, Q> {
        let Some(run) = self.body().run() else {
            unreachable!("run")
        };
        Plane {
            rows: &self.owner.nodes.rows,
            heads: &run.queues,
        }
    }

    fn set<const I: usize>(&self, active: bool) {
        let queue = array::Index::<3>::at::<I>().get(&self.owner.work);
        let groups = &self.owner.groups;
        let hook = &self.owner.parent(self.at).hooks[I % 2];
        if self.at.is_linked(hook) == active {
            return;
        }
        if active {
            unsafe { queue.link_back::<I, _>(groups, self.at, hook) };
        } else {
            unsafe { queue.detach_hook::<false, I, _>(groups, self.at, hook) }
                .0
                .idle();
        }
    }

    fn sync(&self) {
        if let Body::Live(run) = self.body() {
            self.set::<0>(!run.queues.lanes[0].is_empty());
            self.set::<1>(!run.queues.lanes[1].is_empty());
        }
    }

    fn promote(&mut self, node: links::Index, lane: Option<array::Index<2>>)
    where
        P: From<Q>,
    {
        let member = Rows::update(Selected(&mut self.owner.nodes.rows, node));
        let Place::One(_, owner) = member.place else {
            unreachable!("one")
        };
        let value = P::from(owner);
        member.place = linked(node, self.at);
        *self.body_mut() = Body::Live(Run {
            value,
            queues: Heads::new(),
        });
        self.plane().publish(node, lane);
    }

    pub fn get_mut(&mut self) -> Option<&mut P> {
        match self.body_mut() {
            Body::One(_) => None,
            Body::Live(run) | Body::Retired(run) => Some(&mut run.value),
        }
    }

    pub fn push(&mut self, value: T) -> Result<(key::Handle<B>, &mut P), T>
    where
        P: From<Q>,
    {
        let Some(slot) = self.owner.nodes.rows.probe() else {
            return Err(value);
        };
        match self.body() {
            Body::Retired(_) => return Err(value),
            Body::One(node) => self.promote(*node, Some(SECOND)),
            Body::Live(_) => self.set::<1>(true),
        }
        let at = slot.index();
        slot.store(
            &mut self.owner.nodes.rows,
            (),
            Member {
                value,
                place: linked(at, self.at),
            },
        );
        self.plane().publish(at, Some(SECOND));
        let key = key_for(&self.owner.nodes, at);
        let Body::Live(run) = self.body_mut() else {
            unreachable!("live")
        };
        Ok((key, &mut run.value))
    }

    pub fn first(self) -> Pair<'a, P, T, A, B, Q> {
        let at = match self.body() {
            Body::One(node) => *node,
            Body::Live(run) | Body::Retired(run) => match run.queues.order[0].first() {
                Some(at) => at,
                None => unreachable!("empty"),
            },
        };
        Pair { group: self, at }
    }

    pub fn cancel(mut self) {
        if self.owner.probe.is_some_and(|pos| pos.group == self.at) {
            self.owner.probe = Track::<_, _, _, _, true, _>::following(self.owner, self.at);
        }
        match self.body() {
            Body::Retired(_) => (),
            Body::One(node) => {
                let node = *node;
                self.set::<1>(false);
                Rows::discard(Selected(&mut self.owner.nodes.rows, node));
                Rows::discard(Selected(&mut self.owner.groups.rows, self.at));
            }
            Body::Live(_) => {
                self.set::<0>(false);
                self.set::<1>(false);
                let at = self.at;
                let body = self.body_mut();
                let Body::Live(run) = mem::replace(body, Body::One(at)) else {
                    unreachable!("live")
                };
                *body = Body::Retired(run);
                self.set::<2>(true);
            }
        }
    }
}

fn linked<A, Q>(at: links::Index, parent: links::Index) -> Place<A, Q> {
    Place::Linked(Record::from((at, Seed((), parent))))
}

pub struct Pair<'a, P, T, A, B, Q> {
    group: Group<'a, P, T, A, B, Q>,
    at: links::Index,
}

impl<'a, P, T, A, B, Q: Copy> Pair<'a, P, T, A, B, Q> {
    fn row(&self) -> &Member<T, A, Q> {
        self.group.owner.child(self.at)
    }

    pub fn key(&self) -> key::Handle<B> {
        key_for(&self.group.owner.nodes, self.at)
    }

    pub fn parent(&self) -> Result<&P, Q> {
        self.group.owner.payload(self.at)
    }

    pub fn parent_mut(&mut self) -> Option<&mut P> {
        self.group.get_mut()
    }

    pub fn node(&self) -> &T {
        &self.row().value
    }

    pub fn node_mut(&mut self) -> &mut T {
        &mut Rows::update(Selected(&mut self.group.owner.nodes.rows, self.at)).value
    }

    pub fn group(self) -> Group<'a, P, T, A, B, Q> {
        self.group
    }

    pub fn is_head(&self) -> bool {
        match &self.row().place {
            Place::One(..) => true,
            Place::Linked(row) => row.node.hooks[0].prev_index().is_none(),
        }
    }

    pub fn is_linked(&self) -> bool {
        match &self.row().place {
            Place::One(..) => true,
            Place::Linked(row) => row.hook.is_linked(self.at),
        }
    }

    pub fn advance(&mut self) {
        let owner = &mut self.group.owner;
        if let Some(pos) = owner.probe
            && pos.node == self.at
        {
            owner.probe = Track::<_, _, _, _, true, _>::after(owner, pos);
        }
    }

    pub fn transfer<const TO_SECOND: bool>(&mut self) -> Option<&mut P>
    where
        P: From<Q>,
    {
        self.advance();
        let lane = if TO_SECOND { SECOND } else { FIRST };
        match self.group.body() {
            Body::One(_) => self.group.promote(self.at, Some(lane)),
            Body::Live(_) => {
                let plane = self.group.plane();
                plane.detach(self.at, false)?;
                plane.push(self.at, lane);
            }
            Body::Retired(_) => return None,
        }
        self.group.sync();
        self.parent_mut()
    }

    pub fn detach(&mut self)
    where
        P: From<Q>,
    {
        self.advance();
        if let Body::One(_) = self.group.body() {
            self.group.promote(self.at, None);
        } else if self.group.plane().detach(self.at, true).is_none() {
            return;
        }
        self.group.sync();
    }

    pub fn discard_next(mut self) -> Option<Self> {
        if matches!(self.group.body(), Body::One(_)) {
            self.group.cancel();
            return None;
        }
        self.advance();
        let plane = self.group.plane();
        let next = plane.unlink(self.at);
        let empty = plane.heads.order[0].is_empty();
        self.group.sync();
        Rows::discard(Selected(&mut self.group.owner.nodes.rows, self.at));
        if empty {
            if matches!(self.group.body(), Body::Retired(_)) {
                self.group.set::<2>(false);
            }
            Rows::discard(Selected(&mut self.group.owner.groups.rows, self.group.at));
        }
        self.at = next?;
        Some(self)
    }
}
