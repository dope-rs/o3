use crate::depot::map::keyed::sealed::buckets::groups::{
    Body, FIRST, Grouped, Place, SECOND, key_for,
};
use crate::depot::{arena::slab::key, queue::links};

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub(super) group: links::Index,
    pub(super) node: links::Index,
}

pub struct Track<'a, P, T, A, B, const PROBE: bool, Q> {
    pub(super) owner: &'a Grouped<P, T, A, B, Q>,
    pub(super) pos: Position,
}

impl<'a, P, T, A, B, const PROBE: bool, Q: Copy> Track<'a, P, T, A, B, PROBE, Q> {
    pub(super) fn first_at(
        owner: &Grouped<P, T, A, B, Q>,
        group: links::Index,
    ) -> Option<Position> {
        let node = match &owner.parent(group).value {
            Body::One(at) => *at,
            Body::Live(run) => run
                .queues
                .end::<false>(if PROBE { SECOND } else { FIRST })?,
            Body::Retired(_) => unreachable!("retired"),
        };
        Some(Position { group, node })
    }

    pub(super) fn following(
        owner: &Grouped<P, T, A, B, Q>,
        group: links::Index,
    ) -> Option<Position> {
        let hook = &owner.parent(group).hooks[usize::from(PROBE)];
        Self::first_at(owner, hook.next_index()?)
    }

    pub(super) fn after(owner: &Grouped<P, T, A, B, Q>, pos: Position) -> Option<Position> {
        if let Place::Linked(row) = &owner.child(pos.node).place
            && let Some(node) = row.hook.adjacent::<false>(2)
        {
            return Some(Position { node, ..pos });
        }
        Self::following(owner, pos.group)
    }

    pub fn parent(&self) -> Result<&'a P, Q> {
        self.owner.payload(self.pos.node)
    }

    pub fn node(&self) -> &'a T {
        &self.owner.child(self.pos.node).value
    }

    pub fn key(&self) -> key::Handle<B> {
        key_for(&self.owner.nodes, self.pos.node)
    }

    pub fn advance(self) -> Option<Self> {
        Some(Self {
            owner: self.owner,
            pos: Self::after(self.owner, self.pos)?,
        })
    }
}
