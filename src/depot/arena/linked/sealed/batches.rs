//! Fixed lazy storage and its slot reservations.

use std::{mem, num::NonZero};

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{array::copy, capacity},
};

pub struct Row<H, D> {
    pub data: D,
    pub head: H,
    next: Option<NonZero<u16>>,
}

pub struct Released;

/// Fixed lazy storage for dropless nodes with an embedded free link.
///
/// Physical indices identify the current slot, not an occupant generation.
pub struct Fixed<H, D> {
    nodes: array::raw::Block<mem::MaybeUninit<Row<H, D>>, u16, State>,
}

struct State {
    free: Option<NonZero<u16>>,
    initialized: u16,
    available: u16,
    _thread: ThreadBound,
}

fn offset(index: NonZero<u16>) -> usize {
    usize::from(index.get() - 1)
}

impl State {
    /// # Safety
    /// This is the exact live node at index in this state's backing. Its sole
    /// return right is transferred here before its reserved credit is refunded.
    unsafe fn recycle<H, D>(&mut self, index: NonZero<u16>, node: &mut Row<H, D>) {
        node.next = Some(self.free.replace(index).unwrap_or(index));
    }
}

impl<H, D> Fixed<H, D> {
    /// Admits at most u16::MAX resident slots before allocating their backing.
    pub fn try_new(capacity: capacity::Count) -> Result<Self, alloc::Error> {
        const {
            assert!(!mem::needs_drop::<Row<H, D>>());
            assert!(mem::size_of::<Self>() == mem::size_of::<usize>() + 8);
        }
        let Ok(count) = u16::try_from(capacity.raw()) else {
            return Err(alloc::Overflow.into());
        };
        let state = State {
            free: None,
            initialized: 0,
            available: count,
            _thread: ThreadBound::NEW,
        };
        Ok(Self {
            nodes: array::raw::Block::try_new(count, state)?,
        })
    }

    /// Reserves and initializes the complete batch before lending its exact owner.
    pub fn reserve<const C: usize, I: Copy>(
        &mut self,
        inputs: &copy::Vec<I, C>,
    ) -> Option<Batch<'_, H, D, C>>
    where
        H: From<I>,
        D: From<I>,
    {
        let (state, nodes) = self.nodes.parts_mut();
        let len = inputs.len();
        if len > usize::from(state.available) {
            return None;
        }
        state.available -= len as u16;
        let mut indices = copy::Vec::new();
        let mut fill = indices.map_from(inputs);
        while let Some(((_, &input), out)) = fill.row() {
            let index = if let Some(index) = state.free {
                // SAFETY: the free head names an initialized slot in these nodes.
                let node = unsafe { nodes.get_unchecked_mut(offset(index)).assume_init_mut() };
                node.head = H::from(input);
                let next = node.next.take();
                state.free = if next == Some(index) { None } else { next };
                index
            } else {
                let offset = state.initialized;
                // SAFETY: one debited credit and an empty free chain prove
                // offset < capacity <= u16::MAX. Each new node extends the prefix.
                unsafe { nodes.get_unchecked_mut(usize::from(offset)) }.write(Row {
                    data: D::from(input),
                    head: H::from(input),
                    next: None,
                });
                state.initialized = offset.wrapping_add(1);
                unsafe { NonZero::new_unchecked(state.initialized) }
            };
            out.insert(index);
        }
        Some(Batch {
            owner: self,
            indices: indices.into_iter(),
        })
    }

    pub fn get(&self, index: NonZero<u16>) -> Option<&Row<H, D>> {
        if index.get() > self.nodes.state().initialized {
            return None;
        }
        // SAFETY: all positions below initialized have been written.
        let node = unsafe { self.nodes.get_unchecked(offset(index)).assume_init_ref() };
        node.next.is_none().then_some(node)
    }

    pub fn get_mut(&mut self, index: NonZero<u16>) -> Option<&mut Row<H, D>> {
        Some(self.live_mut(index)?.1)
    }

    fn live_mut(&mut self, index: NonZero<u16>) -> Option<(&mut State, &mut Row<H, D>)> {
        let (state, nodes) = self.parts();
        let node = nodes.get_mut(offset(index))?;
        node.next.is_none().then_some((state, node))
    }

    /// Lends both live slots only when the physical indices are distinct.
    pub fn pair_mut(&mut self, indices: [NonZero<u16>; 2]) -> Option<[&mut Row<H, D>; 2]> {
        let [left, right] = self.parts().1.get_disjoint_mut(indices.map(offset)).ok()?;
        if left.next.is_some() || right.next.is_some() {
            return None;
        }
        Some([left, right])
    }

    pub fn remove(&mut self, index: NonZero<u16>) -> Option<Released> {
        let (state, node) = self.live_mut(index)?;
        // SAFETY: the exclusive initialized slot was live at this exact index.
        unsafe { state.recycle(index, node) };
        state.available = state.available.wrapping_add(1);
        Some(Released)
    }

    fn parts(&mut self) -> (&mut State, &mut [Row<H, D>]) {
        let (state, nodes) = self.nodes.parts_mut();
        let nodes = unsafe {
            nodes
                .get_unchecked_mut(..usize::from(state.initialized))
                .assume_init_mut()
        };
        (state, nodes)
    }
}

/// Initialized slots retained by their exact owner until publication or refund.
#[must_use]
pub struct Batch<'a, H, D, const C: usize> {
    owner: &'a mut Fixed<H, D>,
    indices: copy::IntoIter<NonZero<u16>, C>,
}

impl<H, D, const C: usize> Batch<'_, H, D, C> {
    /// Publishes the next reserved physical slot and lends its initialized node.
    pub fn take(&mut self) -> Option<(NonZero<u16>, &mut Row<H, D>)> {
        let index = self.indices.next()?;
        // SAFETY: reserve initialized exactly len indices and retains all their
        // distinct live slots under this exclusive owner until publication.
        let node = unsafe { self.owner.parts().1.get_unchecked_mut(offset(index)) };
        Some((index, node))
    }

    pub fn get_mut(&mut self, index: NonZero<u16>) -> Option<&mut Row<H, D>> {
        self.owner.get_mut(index)
    }
}

impl<H, D, const C: usize> Drop for Batch<'_, H, D, C> {
    fn drop(&mut self) {
        let pending = self.indices.len();
        if pending == 0 {
            return;
        }
        let (state, nodes) = self.owner.parts();
        for index in &mut self.indices {
            // SAFETY: all remaining indices were initialized at reservation. Neither
            // publication nor safe node access can free an unpublished reservation.
            unsafe { state.recycle(index, nodes.get_unchecked_mut(offset(index))) };
        }
        state.available = state.available.wrapping_add(pending as u16);
    }
}
