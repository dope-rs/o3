use crate::depot::queue::{indexed::fifo::staged, links};

/// One represented position retaining its exact interior table owner.
pub type Member<'a, K, Q, P, I = u32> = Position<'a, K, Q, P, (), I>;

/// An exclusively held slot in its admitted payload phase.
pub type Slot<'a, K, Q, P, S, I = u32> = Position<'a, K, Q, P, Held<S>, I>;

#[repr(transparent)]
pub struct Held<S>(pub(in crate::depot) S);

#[must_use]
pub struct Position<'a, K, Q, P, S, I: crate::depot::raw::Compact> {
    pub(in crate::depot) owner: &'a staged::Table<K, Q, P, I>,
    pub(in crate::depot) index: links::Index,
    pub(in crate::depot) phase: S,
}

impl<'a, K, Q, P, S, I: crate::depot::raw::Compact> Position<'a, K, Q, P, S, I> {
    /// # Safety
    /// The table is exclusively borrowed for the result and this node is in D,
    /// with its exact predecessor if occupied.
    pub(in crate::depot) unsafe fn into_phase<D>(self, phase: D) -> Slot<'a, K, Q, P, D, I> {
        Position {
            owner: self.owner,
            index: self.index,
            phase: Held(phase),
        }
    }
}

impl<'a, K, Q, P, I: crate::depot::raw::Compact> Member<'a, K, Q, P, I> {
    pub fn get(owner: &'a staged::Table<K, Q, P, I>, index: I) -> Option<Self> {
        let index = index.into_raw() as usize;
        if index >= owner.nodes.len() {
            return None;
        }
        Some(Self {
            owner,
            index: unsafe { links::Index::new_usize(index) },
            phase: (),
        })
    }

    /// Reports whether the original table has any queued member.
    pub fn has_queued(&self) -> bool {
        self.owner.nodes.state().head.get().is_some()
    }
}

const _: () = {
    assert!(size_of::<Member<'static, (), (), ()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Member<'static, (), (), ()>>>() == 2 * size_of::<usize>());
};
