use std::{mem::MaybeUninit, ptr};

use crate::depot::arena::slab::{self, Vacancy, external};

/// Owns a physical reservation while retaining the unspent external identity.
pub type Grant<'a, T, G, Tag = (), const PARTITIONS: usize = 1> =
    Reservation<'a, slab::Vacant<external::Pending<'a, T, G, PARTITIONS>, Tag>, G>;

#[must_use = "a slab vacancy grant must be reserved or released"]
pub struct Reservation<'a, B, G: external::Generation> {
    pub(in crate::depot::arena::slab::external) inner: B,
    state: &'a mut Option<G>,
    generation: G,
}

impl<'a, B, G: external::Generation> Reservation<'a, B, G> {
    pub(super) fn try_new(
        state: &'a mut Option<G>,
        acquire: impl FnOnce() -> Option<B>,
    ) -> Result<Self, Vacancy> {
        let epoch = state.ok_or(Vacancy::IdentityExhausted)?;
        let inner = acquire().ok_or(Vacancy::Full)?;
        Ok(Self {
            inner,
            state,
            generation: epoch,
        })
    }
}

impl<'a, T, G: external::Generation, Tag, const PARTITIONS: usize>
    Grant<'a, T, G, Tag, PARTITIONS>
{
    pub fn reserve(self) -> external::VacantSlot<'a, T, G, Tag, PARTITIONS> {
        *self.state = self.generation.next();
        self.inner.with_state(self.generation)
    }
}

impl<'a, T, G: external::Generation, Tag> external::Anchor<'a, T, G, Tag> {
    pub fn index(&self) -> u32 {
        self.inner.index()
    }

    pub fn uninit(&mut self) -> &mut MaybeUninit<T> {
        let stamp = self.inner.entry.uninit().as_mut_ptr();
        // SAFETY: this exact reservation owns the inactive stamped payload.
        unsafe { &mut *ptr::addr_of_mut!((*stamp).value).cast::<MaybeUninit<T>>() }
    }

    pub fn occupy(
        mut self,
        value: T,
    ) -> (external::Key<G, Tag>, external::Anchored<'a, T, G, Tag>) {
        self.uninit().write(value);
        // SAFETY: the exact reserved value was initialized above.
        unsafe { self.assume_init() }
    }

    /// # Safety
    /// The exact reserved value is initialized, unborrowed, and was not previously pinned.
    pub unsafe fn assume_init(
        mut self,
    ) -> (external::Key<G, Tag>, external::Anchored<'a, T, G, Tag>) {
        let generation = self.generation;
        let stamp = self.inner.entry.uninit().as_mut_ptr();
        // SAFETY: value is initialized by the caller; this writes the only
        // remaining field before the same reservation is published.
        unsafe { ptr::addr_of_mut!((*stamp).generation).write(generation) };
        let (key, value) = unsafe { self.inner.assume_init() };
        *self.state = generation.next();
        (
            external::Key::new(key.index(), generation),
            external::Anchored(value),
        )
    }
}
