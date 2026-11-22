use crate::depot::queue::indexed::fifo::staged;

/// Exclusive phase proof for one indexed staged slot.
pub enum Entry<'queue, Key, Queued, Parked, I: crate::depot::raw::Compact = u32> {
    Vacant(staged::Slot<'queue, Key, Queued, Parked, (), I>),
    Queued(staged::Slot<'queue, Key, Queued, Parked, staged::Queued, I>),
    Parked(staged::Slot<'queue, Key, Queued, Parked, staged::Parked, I>),
}

impl<'a, K, Q, P, I: crate::depot::raw::Compact> Entry<'a, K, Q, P, I> {
    pub fn from_source(
        source: crate::depot::raw::Proof<staged::Member<'a, K, Q, P, I>, staged::Exclusive>,
    ) -> Self {
        let member = source.into_inner();
        let node = crate::depot::raw::StagedNode::of(&member);
        // SAFETY: the exclusive source keeps this phase and predecessor current.
        unsafe {
            match node.phase.get() {
                staged::Phase::Queued => {
                    Self::Queued(member.into_phase(staged::Queued(node.previous.get())))
                }
                staged::Phase::Parked => {
                    Self::Parked(member.into_phase(staged::Parked(node.previous.get())))
                }
                staged::Phase::Vacant => Self::Vacant(member.into_phase(())),
            }
        }
    }
}
