use crate::depot::{
    self,
    queue::{Attach, Ring, links},
};

mod edges;

/// One-word head of a reciprocal ring in a caller-owned hook store.
#[derive(Debug, Default)]
#[repr(transparent)]
pub struct Cycle(links::raw::List);

impl Cycle {
    pub const fn new() -> Self {
        Self(links::raw::List::new())
    }

    pub fn first(&self) -> Option<links::Index> {
        self.0.first()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// # Safety
    /// `index` is the live head of this reciprocal ring in `hooks`.
    pub unsafe fn advance<const PLANE: usize>(
        &self,
        hooks: &(impl depot::raw::Hooks<PLANE> + ?Sized),
        index: links::Index,
    ) -> links::Index {
        Self::next(Ring::<_, true, PLANE>(self, hooks, index))
    }

    pub(in crate::depot::queue) fn next<const PLANE: usize>(
        Ring(cycle, hooks, index): Ring<'_, impl depot::raw::Hooks<PLANE> + ?Sized, true, PLANE>,
    ) -> links::Index {
        let Some(next) = (unsafe { hooks.hook_raw(index) }).next_index() else {
            return index;
        };
        cycle.0.set(Some(next));
        next
    }

    /// # Safety
    /// The detached hook and the reciprocal ring belong to the same hook plane.
    pub unsafe fn push<const PLANE: usize>(
        &self,
        hooks: &(impl depot::raw::Hooks<PLANE> + ?Sized),
        vacant: links::raw::Detached<'_>,
    ) {
        Self::insert::<PLANE>(Attach((self, hooks), vacant))
    }

    pub(in crate::depot::queue) fn insert<const PLANE: usize>(
        Attach((cycle, hooks), vacant): Attach<
            '_,
            (&Self, &(impl depot::raw::Hooks<PLANE> + ?Sized)),
        >,
    ) {
        let (hook, index) = vacant.into_parts();
        let Some(head) = cycle.first() else {
            hook.previous.set(links::Index::END);
            hook.next.set(links::Index::END);
            cycle.0.set(Some(index));
            return;
        };
        let first = unsafe { hooks.hook_raw(head) };
        let back = match first.prev_index() {
            Some(tail) => (tail, unsafe { hooks.hook_raw(tail) }),
            None => (head, first),
        };
        edges::append(back, (index, hook), (head, first));
    }

    /// # Safety
    /// `index` belongs to this reciprocal ring in `hooks`. FRONT proves it is the head.
    pub unsafe fn unlink<const FRONT: bool, const PLANE: usize>(
        &self,
        hooks: &(impl depot::raw::Hooks<PLANE> + ?Sized),
        index: links::Index,
    ) {
        Self::remove(Ring::<_, FRONT, PLANE>(self, hooks, index))
    }

    pub(in crate::depot::queue) fn remove<const FRONT: bool, const PLANE: usize>(
        Ring(cycle, hooks, index): Ring<'_, impl depot::raw::Hooks<PLANE> + ?Sized, FRONT, PLANE>,
    ) {
        let hook = unsafe { hooks.hook_raw(index) };
        if let Some(next) = hook.next_index() {
            let prev = unsafe { links::Index::new_raw(hook.previous.get()) };
            let before = unsafe { hooks.hook_raw(prev) };
            if prev == next {
                before.next.set(links::Index::END);
                before.previous.set(links::Index::END);
            } else {
                let after = unsafe { hooks.hook_raw(next) };
                before.next.set(next.raw());
                after.previous.set(prev.raw());
            }
            if FRONT || cycle.0.is_first(index) {
                cycle.0.set(Some(next));
            }
        } else {
            cycle.0.set(None);
        }
        unsafe { links::raw::Detached::new(hook, index) }.idle();
    }

    pub(in crate::depot::queue) fn requeue<const FRONT: bool>(
        Ring(cycle, hooks, index): Ring<'_, impl depot::raw::Hooks + ?Sized, FRONT>,
    ) {
        let head = if FRONT {
            index
        } else {
            // SAFETY: the retained member proves this ring is nonempty.
            unsafe { cycle.0.front_key() }
        };
        if head == index {
            Self::next(Ring::<_, true>(cycle, hooks, index));
            return;
        }
        edges::move_to_back(Ring::<_, FRONT>(cycle, hooks, index), head);
    }
}

const _: () = assert!(std::mem::size_of::<Cycle>() == std::mem::size_of::<u32>());
