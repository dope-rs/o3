use std::cell::Cell;

use crate::depot::{
    self,
    queue::{links::Index, tagged},
};

/// One independently linkable stable indexed hook.
#[repr(C)]
#[derive(Debug)]
pub struct Hook {
    pub(in crate::depot) previous: Cell<u32>,
    pub(in crate::depot) next: Cell<u32>,
}

impl Hook {
    pub const fn new(index: Index) -> Self {
        Self::vacant(index, None)
    }

    pub const fn parked(index: Index) -> Self {
        Self::vacant(index, Some(index))
    }

    pub(in crate::depot) const fn vacant(index: Index, next: Option<Index>) -> Self {
        Self {
            previous: Cell::new(index.raw()),
            next: Cell::new(Index::encode(next)),
        }
    }

    pub fn is_linked(&self, index: usize) -> bool {
        Index::try_new(index).is_some_and(|index| index.is_linked(self))
    }

    pub fn next_index(&self) -> Option<Index> {
        Index::decode(self.next.get())
    }

    pub fn prev_index(&self) -> Option<Index> {
        Index::decode(self.previous.get())
    }

    pub fn is_vacant(&self, index: usize) -> bool {
        index < Index::END as usize
            && self.previous.get() == index as u32
            && self.next.get() == Index::END
    }
}

const _: () = {
    assert!(std::mem::size_of::<Hook>() == 2 * std::mem::size_of::<u32>());
    assert!(std::mem::align_of::<Hook>() == std::mem::align_of::<u32>());
    assert!(std::mem::size_of::<&'static Hook>() == std::mem::size_of::<usize>());
};

/// One observed link and its resolved neighbor under the original owner loan.
pub(in crate::depot) enum Neighbor<'a, H> {
    Node(Index, &'a Hook),
    Head(u32, &'a H),
}

impl Hook {
    /// # Safety
    /// The hook is exclusively linked in this head's reciprocal lane.
    /// Only `Index::END` is an endpoint; other words resolve live nodes without topology changes.
    pub(in crate::depot) unsafe fn unlink<
        const PLANE: usize,
        H: tagged::raw::Head,
        S: depot::raw::Hooks<PLANE> + ?Sized,
    >(
        &self,
        head: &H,
        hooks: &S,
    ) {
        let before = self.previous.get();
        let after = self.next.get();
        let neighbor = |word| match Index::decode(word) {
            Some(index) => Neighbor::Node(index, unsafe { hooks.hook_raw(index) }),
            None => Neighbor::Head(word, head),
        };
        // SAFETY: both original neighbors remain live through reciprocal repair.
        unsafe { Self::detach(neighbor(before), neighbor(after)) };
    }

    /// # Safety
    /// The hook is exclusively vacant at `index`; head, endpoint and the
    /// optional adjacent node retain the same reciprocal lane and owner.
    pub(in crate::depot) unsafe fn push<const FRONT: bool, H: tagged::raw::Head>(
        &self,
        head: &H,
        index: Index,
        endpoint: u32,
        adjacent: Option<(Index, &Self)>,
    ) {
        unsafe {
            Self::splice::<FRONT, _>(
                head,
                (index, &self.previous),
                (index, &self.next),
                endpoint,
                adjacent,
            )
        }
    }

    /// # Safety
    /// The first and last cells bound an initialized, disjoint run. The head
    /// and adjacent node retain this run's exclusive destination lane.
    pub(in crate::depot) unsafe fn splice<const FRONT: bool, H: tagged::raw::Head>(
        head: &H,
        first: (Index, &Cell<u32>),
        last: (Index, &Cell<u32>),
        endpoint: u32,
        adjacent: Option<(Index, &Self)>,
    ) {
        tagged::raw::direction::<FRONT, H>();
        let adjacent = adjacent.map(|(adjacent, hook)| {
            let neighbor = if FRONT { &hook.previous } else { &hook.next };
            neighbor.set(if FRONT { last.0 } else { first.0 }.raw());
            adjacent.raw()
        });
        let word = adjacent.unwrap_or(endpoint);
        first.1.set(if FRONT { endpoint } else { word });
        last.1.set(if FRONT { word } else { endpoint });
        // SAFETY: the retained lane's adjacent edge was repaired above.
        if FRONT || adjacent.is_none() {
            unsafe { head.set_first(Some(first.0)) };
        }
        if (!FRONT || adjacent.is_none())
            && let Some(tail) = head.tail()
        {
            tail.set_last(Some(last.0));
        }
    }

    /// # Safety
    /// Both neighbors resolve one exclusive member's unchanged reciprocal
    /// links in the same owner and lane.
    pub(in crate::depot) unsafe fn detach<H: tagged::raw::Head>(
        previous: Neighbor<'_, H>,
        next: Neighbor<'_, H>,
    ) {
        match (previous, next) {
            (Neighbor::Node(before, left), Neighbor::Node(after, right)) => {
                left.next.set(after.raw());
                right.previous.set(before.raw());
            }
            (Neighbor::Head(endpoint, head), Neighbor::Node(after, right)) => {
                unsafe { head.set_first(Some(after)) };
                right.previous.set(endpoint);
            }
            (Neighbor::Node(before, left), Neighbor::Head(endpoint, head)) => {
                left.next.set(endpoint);
                if let Some(tail) = head.tail() {
                    tail.set_last(Some(before));
                }
            }
            (Neighbor::Head(_, head), Neighbor::Head(_, _)) => {
                unsafe { head.set_first(None) };
                if let Some(tail) = head.tail() {
                    tail.set_last(None);
                }
            }
        }
    }
}
