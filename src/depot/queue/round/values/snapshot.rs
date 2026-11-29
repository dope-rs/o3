use std::cell::Cell;

use crate::depot::{
    self,
    queue::round::{
        self, phase,
        values::{Head, Slot},
    },
};

/// A revocable snapshot of a closed payload owner's admitted resident and lane.
pub struct Snapshot<'a, T: Copy, const G: usize, P, const N: usize = 0>(
    pub(super) round::Snapshot<&'a round::Lanes<Cell<Option<T>>, G, N>, P>,
);

impl<'a, T: Copy, const G: usize, P, const N: usize> Snapshot<'a, T, G, P, N> {
    /// Copies the admitted payload before reentry, then revalidates through the same owner.
    fn filter<const FAIR: bool>(&self, test: impl FnOnce(T) -> bool) -> Option<Head<'a, T, G, N>> {
        self.0
            .filter::<FAIR>(|head| test(Head(head).get()))
            .map(Head)
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Snapshot<'a, T, G, round::Place, N> {
    pub fn insert(
        source: depot::raw::Proof<&Self, depot::index::Initialized<super::Values<T, G, N>>>,
    ) -> bool {
        source.into_inner().0.set()
    }

    pub fn slot(&self) -> Slot<'a, T, G, N> {
        Slot(self.0.slot())
    }

    /// Schedules an accepted payload after checking equality and current initialization.
    /// Returns the callback's context, preserving queue order when already present.
    /// Equality may reenter, so initialization is checked again before insertion.
    pub fn set<R>(&self, test: impl FnOnce(T) -> Option<R>) -> Option<(bool, R)>
    where
        T: PartialEq,
    {
        let entry = self.0.slot().get();
        let before = entry.get()?;
        let result = test(before)?;
        if entry.get() != Some(before) {
            return None;
        }
        entry.get()?;
        Some((self.0.set(), result))
    }

    /// Replaces this payload and moves it to this destination's tail.
    pub fn push(&self, value: T) {
        self.0.slot().get().set(Some(value));
        self.0.push();
    }
}

impl<T: Copy, const G: usize, const N: usize> Snapshot<'_, T, G, round::Front, N> {
    pub fn pop_if(self, test: impl FnOnce(T) -> bool) -> Option<T> {
        Some(self.filter::<false>(test)?.pop())
    }
}

impl<T: Copy, const G: usize, const N: usize> Snapshot<'_, T, G, round::Turn, N> {
    pub fn pop_if(self, test: impl FnOnce(T) -> bool) -> Option<T> {
        let head = self.filter::<true>(test)?;
        // SAFETY: the callback ended and both exact front memberships were revalidated.
        Some(Head::consume(unsafe { depot::raw::Proof::new(head) }))
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> depot::raw::Admit
    for depot::raw::Proof<Snapshot<'a, T, G, round::Front, N>, phase::Ready>
{
    type Output = Option<Head<'a, T, G, N>>;

    fn admit(self) -> Self::Output {
        let snapshot = self.into_inner();
        // SAFETY: projection preserves this closed owner's source and retained Ready loan.
        let source = unsafe { depot::raw::Proof::<_, phase::Ready>::new(snapshot.0) };
        depot::raw::Admit::admit(source).map(Head)
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> depot::raw::Admit
    for depot::raw::Proof<Snapshot<'a, T, G, round::Turn, N>, phase::Ready>
{
    type Output = Option<depot::raw::Proof<Head<'a, T, G, N>, phase::Active>>;

    fn admit(self) -> Self::Output {
        let snapshot = self.into_inner();
        // SAFETY: projection preserves this closed owner's source and retained Ready loan.
        let source = unsafe { depot::raw::Proof::<_, phase::Ready>::new(snapshot.0) };
        let head = depot::raw::Admit::admit(source)?;
        // SAFETY: the same closed owner's initialized head retains the admitted active turn.
        Some(unsafe { depot::raw::Proof::new(Head(head.into_inner())) })
    }
}
