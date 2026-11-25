use std::{convert, marker, mem, num::NonZero};

use cycle::Policy;

use crate::{
    depot::{
        arena::slab::{
            self, entries,
            entry::Slot,
            external,
            key::{self, cycle},
            storage::{self, Plane},
        },
        queue::links,
    },
    mem::Lease,
};

pub struct Pending<
    'a,
    T,
    const MAX: u32 = { u32::MAX },
    M: entries::Mode = entries::Exclusive<false>,
    const PARTITIONS: usize = 1,
    P = (),
    S = storage::Heap,
> where
    S: storage::Storage,
{
    pub(in crate::depot::arena::slab::entries) plane: marker::PhantomData<fn(P) -> P>,
    pub(in crate::depot::arena::slab) core: &'a entries::Core<T, MAX, M, PARTITIONS, S>,
    pub(in crate::depot::arena::slab::entries) slot: &'a storage::Slot<T, MAX, M>,
}

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, P, S>
    Pending<'a, T, MAX, M, PARTITIONS, P, S>
where
    S: storage::Storage,
{
    pub(in crate::depot::arena::slab) fn index(&self) -> links::Index {
        // SAFETY: the retained slot belongs to this allocation, whose capacity excludes END.
        unsafe { self.slot.index(self.core.slots.as_ref()) }
    }

    pub(in crate::depot::arena::slab) fn generation(&self) -> key::Generation<MAX> {
        <M::Cycle as Policy>::generation(self.slot.generation.get())
    }

    pub(super) fn issue(self) -> entries::Issued<'a, T, MAX, M, PARTITIONS, P, S> {
        Lease::open(self, ())
    }

    /// Initializes the reservation and publishes its dense position.
    /// The reserved slot proves `pos < capacity <= u32::MAX`.
    pub(in crate::depot) fn install(
        self,
        value: T,
    ) -> entries::Busy<'a, T, MAX, M, PARTITIONS, P, S> {
        let hold = mem::ManuallyDrop::new(self);
        let index = hold.index();
        let pos = hold.core.len.get();
        // SAFETY: this reservation exclusively owns the inactive value storage
        // and proves that the next dense position is below capacity. Its index
        // is initialized before publishing the longer live prefix.
        unsafe {
            hold.slot.write_value(value);
            hold.core
                .slots
                .tail()
                .get_unchecked(pos as usize)
                .set(mem::MaybeUninit::new(index.raw()));
        }
        hold.core.len.set(pos + 1);
        hold.slot.position.set(pos);
        hold.slot.state.set(M::TAKEN);
        entries::Busy {
            plane: hold.plane,
            core: hold.core,
            slot: hold.slot,
        }
    }

    pub(in crate::depot::arena::slab) fn reject(self) {
        match <M::Cycle as Policy>::next::<MAX>(self.slot.generation.get()) {
            Ok(epoch) => self.slot.generation.set(epoch),
            Err(retired) => {
                let hold = mem::ManuallyDrop::new(self);
                hold.slot.state.set(slab::State::Retired(retired));
                if let Some(count) = hold.core.slots.retired() {
                    count.set(count.get().wrapping_add(1));
                }
            }
        }
    }
}

impl<T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, P, S> Drop
    for Pending<'_, T, MAX, M, PARTITIONS, P, S>
where
    S: storage::Storage,
{
    fn drop(&mut self) {
        let index = self.index().raw();
        let head = self.core.partition(index).replace(index);
        // SAFETY: this reservation owns the non-value union member of its exact slot.
        unsafe {
            self.slot.set_links(crate::depot::raw::SlabLinks {
                next: head,
                prev: entries::NONE,
            });
        }
        self.slot.state.set(slab::State::Free);
        if head != entries::NONE {
            // SAFETY: this owner's previous free head remains free and in bounds.
            unsafe {
                self.core
                    .slots
                    .as_ref()
                    .get_unchecked(head as usize)
                    .set_prev(index);
            }
        }
    }
}

impl<T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, P, S> crate::mem::Return
    for Pending<'_, T, MAX, M, PARTITIONS, P, S>
where
    S: storage::Storage,
{
    type Item = ();

    fn return_item(self, (): ()) {
        self.reject();
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, const ROOT: bool>
    slab::Vacant<entries::Pending<'a, T, MAX, M, PARTITIONS>, Tag, ROOT>
{
    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        let key = key::Handle::new(self.entry.index().raw(), self.entry.generation());
        self.commit(value);
        key
    }

    pub(in crate::depot::arena::slab) fn commit(self, value: T) {
        drop(self.entry.install(value));
    }

    pub fn stage(
        self,
        value: T,
    ) -> slab::Staged<entries::Installed<'a, T, MAX, M, PARTITIONS>, Tag, ROOT> {
        slab::Staged::new(self.entry.stage(value))
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize> Pending<'a, T, MAX, M, N> {
    pub(in crate::depot::arena::slab) fn stage(
        self,
        value: T,
    ) -> entries::Installed<'a, T, MAX, M, N> {
        Lease::open(self.install(value), ())
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool>
    slab::Vacant<entries::Pending<'a, T, MAX, entries::Interior<RECYCLE>>, Tag>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// Issues this identity; dropping before installation retires its generation.
    pub fn reserve(self) -> slab::Reserved<'a, T, Tag, MAX, RECYCLE> {
        slab::Vacant::new(self.entry.issue())
    }

    pub fn occupy(
        self,
        value: T,
    ) -> slab::Borrowed<entries::Busy<'a, T, MAX, entries::Interior<RECYCLE>>, Tag> {
        slab::Borrowed::new(self.entry.install(value))
    }

    pub fn reject(self) {
        self.entry.reject();
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool> slab::Reserved<'a, T, Tag, MAX, RECYCLE>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn position(&self) -> NonZero<u32> {
        self.entry.sink().index().position()
    }

    pub fn key(&self) -> key::Handle<Tag, MAX> {
        let entry = self.entry.sink();
        key::Handle::new(entry.index().raw(), entry.generation())
    }

    pub fn occupy(
        self,
        value: T,
    ) -> slab::Borrowed<entries::Busy<'a, T, MAX, entries::Interior<RECYCLE>>, Tag> {
        slab::Borrowed::new(self.entry.into_parts().0.install(value))
    }
}

impl<'a, T, G: external::Generation, Tag>
    external::Vacant<
        entries::Pending<'a, external::Stamped<T, G>, 1, entries::Interior<true>, 1>,
        Tag,
        true,
        G,
    >
{
    pub fn insert(self, value: T) -> external::Key<G, Tag> {
        let key = self.key();
        self.stage(value).publish();
        key
    }
}

/// An issued slot awaiting restoration; dropping it retires the original identity.
impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, P, const ROOT: bool>
    slab::Withdrawn<
        entries::Issued<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, P>,
        Tag,
        ROOT,
    >
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn insert(
        self,
        value: T,
    ) -> slab::Occupied<
        entries::Busy<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS, P>,
        Tag,
        ROOT,
    > {
        let (pending, ()) = self.entry.into_parts();
        slab::Occupied::new(pending.install(value))
    }
}

const _: () = {
    type Slot = slab::Withdrawn<entries::Issued<'static, u64>>;
    let _: [(); 2 * size_of::<usize>()] = [(); size_of::<Slot>()];
    let _: [(); size_of::<Slot>()] = [(); size_of::<Option<Slot>>()];
};

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize, const ROOT: bool>
    slab::Vacant<entries::Pending<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>, Tag, ROOT>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// Returns the reserved physical index without issuing an identity.
    pub fn index(&self) -> links::Index {
        self.entry.index()
    }

    pub fn stage_with(
        self,
        build: impl FnOnce(links::Index) -> T,
    ) -> slab::Staged<
        entries::Installed<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>,
        Tag,
        ROOT,
    > {
        let value = build(self.entry.index());
        self.stage(value)
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize>
    slab::Vacant<entries::Pending<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>, Tag>
where
    cycle::Mode<RECYCLE>: Policy,
{
    /// Splits the whole owner loan into one reserved slot and a distinct occupied slot.
    pub fn try_split(
        self,
        key: key::Handle<Tag, MAX>,
    ) -> Replaced<'a, T, Tag, MAX, RECYCLE, PARTITIONS> {
        let entry = entries::Occupied::try_key(self.entry.core, key)?;
        Ok((
            slab::Vacant::new(self.entry),
            slab::Occupied::new(entry.take()),
        ))
    }
}

type Replaced<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const PARTITIONS: usize> = Result<
    (
        slab::Vacant<
            entries::Pending<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>,
            Tag,
            false,
        >,
        slab::Occupied<
            entries::Busy<'a, T, MAX, entries::Exclusive<RECYCLE>, PARTITIONS>,
            Tag,
            false,
        >,
    ),
    key::Error<Tag, MAX, convert::Infallible, <cycle::Mode<RECYCLE> as Policy>::Retired>,
>;

impl<'a, T, G: external::Generation, Tag, const N: usize, P>
    external::OccupiedSlot<'a, T, G, Tag, N, P>
{
    pub fn retire(self) -> external::WithdrawnSlot<'a, T, G, Tag, N, P> {
        let pending = self.entry.detach();
        pending.slot.state.set(slab::State::Reserved);
        Lease::open(Slot::from_parts(pending, external::Logical), ())
    }
}

impl<'a, T, G: external::Generation, Tag, const N: usize, P> crate::mem::Return
    for external::Staged<
        Pending<'a, external::Stamped<T, G>, 1, entries::Exclusive<true>, N, P>,
        Tag,
    >
{
    type Item = ();

    fn return_item(self, (): ()) {
        // SAFETY: this detached reservation owns its initialized stamped payload.
        unsafe { self.entry.slot.drop_value() };
        self.entry.reject();
    }
}

impl<'a, T, G: external::Generation, Tag, const N: usize, P>
    external::WithdrawnSlot<'a, T, G, Tag, N, P>
{
    pub fn get_mut(&mut self) -> &mut T {
        let slot = self.parts_mut().0.entry.slot;
        // SAFETY: this lease uniquely owns its initialized stamped payload.
        // The owner loan prevents disarming or recycling while T is borrowed.
        unsafe { &mut (*slot.value_ptr()).value }
    }

    pub fn into_uninit(
        self,
    ) -> external::Staged<
        entries::Issued<'a, external::Stamped<T, G>, 1, entries::Exclusive<true>, N, P>,
        Tag,
    > {
        let (slot, ()) = self.into_parts();
        Slot::from_parts(slot.entry.issue(), external::Logical)
    }
}

impl<'a, T, G: external::Generation, Tag, const N: usize, P>
    external::Staged<
        entries::Issued<'a, external::Stamped<T, G>, 1, entries::Exclusive<true>, N, P>,
        Tag,
    >
{
    pub fn get_mut(&mut self) -> &mut mem::MaybeUninit<T> {
        let slot = self.entry.sink().slot;
        // SAFETY: the exact inactive payload remains exclusive through this owner loan.
        unsafe {
            &mut *std::ptr::addr_of_mut!((*slot.value_ptr()).value).cast::<mem::MaybeUninit<T>>()
        }
    }
}
