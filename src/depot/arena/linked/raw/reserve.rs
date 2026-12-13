use crate::depot::{
    self,
    arena::linked::{self, fifo::ends},
    array, capacity,
};
use crate::mem::credit;
use std::{marker, mem};

/// Capacity retained by one input traversal, including its recycled slots.
pub struct Reserve<T, H: linked::Source<T>, Tag = ()> {
    pub(in crate::depot::arena::linked) owner: H,
    pub(in crate::depot::arena::linked) remaining: u32,
    domain: marker::PhantomData<fn(*mut T, *mut Tag)>,
}

impl<T, H: linked::Source<T>, Tag> Reserve<T, H, Tag> {
    pub(crate) fn try_new(owner: H, count: capacity::Count) -> Result<Self, credit::Error> {
        owner.store().check(count)?;
        // SAFETY: this store just admitted the complete count.
        Ok(unsafe { Self::new(owner, count) })
    }

    /// # Safety
    /// This exact store currently has at least `count` available slots.
    pub(crate) unsafe fn new(owner: H, count: capacity::Count) -> Self {
        owner.store().debit(count);
        Self {
            owner,
            remaining: count.raw(),
            domain: marker::PhantomData,
        }
    }
}

impl<'a, T, Tag> Reserve<T, &'a linked::raw::Store<T>, Tag> {
    pub(crate) fn try_credit(&mut self) -> Option<depot::raw::Proof<&mut Self, linked::Available>> {
        if self.remaining == 0 {
            return None;
        }
        Some(unsafe { depot::raw::Proof::available(self) })
    }

    /// Consumes one proved outstanding reservation without repeating admission.
    pub fn claim(
        proof: depot::raw::Proof<&mut Self, linked::Available>,
        value: T,
    ) -> linked::raw::Live<T, &'a linked::raw::Store<T>, Tag> {
        linked::raw::Live::claim::<0>(Self::spend(proof), value)
    }

    pub(super) fn spend(
        proof: depot::raw::Proof<&mut Self, linked::Available>,
    ) -> linked::raw::Debit<&'a linked::raw::Store<T>> {
        let reserve = proof.into_inner();
        reserve.remaining = reserve.remaining.wrapping_sub(1);
        linked::raw::Debit(reserve.owner)
    }

    /// Returns this exact store's vacant slot to the traversal's reserved capacity.
    pub fn recycle(proof: Vacancy<'_, 'a, Self, T, Tag>) {
        let (reserve, slot) = proof.into_inner();
        // SAFETY: this proof transfers the slot back to this traversal's reserved count.
        let (store, index) = unsafe { slot.0.into_parts() };
        unsafe {
            linked::raw::Removed::<T, linked::raw::Borrow<'a, T, false>, Tag, false>::new(
                store, index,
            )
        }
        .release();
        reserve.remaining = reserve.remaining.wrapping_add(1);
    }
}

impl<'a, T, Tag> Reserve<T, linked::raw::Bound<'a, T, Tag>, Tag> {
    pub(crate) fn take_vacant(
        &mut self,
    ) -> Option<linked::raw::Vacant<T, linked::raw::Bound<'_, T, Tag>, Tag>> {
        self.remaining = self.remaining.checked_sub(1)?;
        Some(linked::raw::Vacant::claim(Self::debit(self)))
    }

    fn debit(reserve: &mut Self) -> linked::raw::Debit<linked::raw::Bound<'_, T, Tag>> {
        let owner = &mut reserve.owner;
        linked::raw::Debit(linked::raw::Bound {
            store: owner.store,
            state: owner.state,
        })
    }

    pub fn vacant<'s>(
        proof: depot::raw::Proof<&'s mut mem::ManuallyDrop<Self>, linked::Available>,
    ) -> linked::raw::Vacant<T, linked::raw::Bound<'s, T, Tag>, Tag> {
        linked::raw::Vacant::claim(Self::debit(proof.into_inner()))
    }

    pub fn append(
        proof: depot::raw::Proof<&mut mem::ManuallyDrop<Self>, linked::Available>,
        value: T,
    ) {
        Self::push(Self::debit(proof.into_inner()), value);
    }

    fn push(debit: linked::raw::Debit<linked::raw::Bound<'_, T, Tag>>, value: T) {
        linked::raw::Live::claim::<0>(debit, value).publish::<false>();
    }

    pub(in crate::depot) fn try_extend<const N: usize>(
        owner: linked::raw::Bound<'a, T, Tag>,
        source: &mut array::IntoIter<T, N>,
    ) -> Result<(), credit::Error> {
        let mut reserve = mem::ManuallyDrop::new(Self::try_new(owner, source.remaining())?);
        for value in source {
            Self::push(Self::debit(&mut reserve), value);
        }
        Ok(())
    }
}

impl<T, Tag> Reserve<T, &linked::raw::Store<T>, Tag> {
    /// # Safety
    /// The distinct source solely owns this nonempty chain of the reserved length.
    /// Conversion returns normally without observing or changing either store.
    pub(crate) unsafe fn move_from(
        self,
        source: &linked::raw::Store<impl Into<T>>,
        links: ends::Exclusive<linked::raw::Index<Tag>>,
    ) -> ends::Exclusive<linked::raw::Index<Tag>> {
        let mut output = ends::Exclusive::empty();
        // SAFETY: the entire input is transferred before the empty destination.
        unsafe {
            self.move_through::<false>(source, links.head_raw(), links.tail_raw(), &mut output)
        };
        output
    }

    /// # Safety
    /// The distinct source solely owns the reserved run and retains its suffix. The destination has a tail when NONEMPTY.
    /// Conversion returns normally without observing or changing either store.
    pub(crate) unsafe fn move_through<const NONEMPTY: bool>(
        self,
        source: &linked::raw::Store<impl Into<T>>,
        head: linked::raw::Index<Tag>,
        stop: linked::raw::Index<Tag>,
        suffix: &mut ends::Exclusive<linked::raw::Index<Tag>>,
    ) {
        let reserve = mem::ManuallyDrop::new(self);
        let store = reserve.owner;
        let after = suffix.head_raw();
        // SAFETY: the reservation covers the run and this is the store's current fresh frontier.
        let (first, last) = unsafe {
            store.move_run::<false, _>(
                source,
                (head, stop),
                after.raw(),
                reserve.remaining,
                store.initialized.get(),
            )
        };
        let tail = if !NONEMPTY && after == linked::raw::Index::NONE {
            last
        } else {
            suffix.tail_raw()
        };
        // SAFETY: these ends now cover the transferred run and its original suffix.
        *suffix = unsafe { ends::Exclusive::from_ends(first, tail) };
    }
}

impl<T, H: linked::Source<T>, Tag> Drop for Reserve<T, H, Tag> {
    fn drop(&mut self) {
        self.owner.store().refund(self.remaining);
    }
}

const _: () = assert!(
    mem::size_of::<Reserve<u64, &'_ linked::raw::Store<u64>>>() == 2 * mem::size_of::<usize>()
);

type Vacancy<'s, 'a, S, T, Tag> = depot::raw::Proof<
    (
        &'s mut S,
        linked::raw::Vacant<T, &'a linked::raw::Store<T>, Tag>,
    ),
    linked::Same,
>;
