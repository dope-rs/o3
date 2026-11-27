use std::{convert, mem, num::NonZero};

use super::Pending;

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

impl<'a, T, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, P, S>
    Pending<'a, T, MAX, M, PARTITIONS, P, S>
where
    S: storage::Storage,
{
    pub(in crate::depot::arena::slab) fn index(&self) -> links::Index {
        // SAFETY: the retained slot belongs to this allocation, whose capacity excludes END.
        unsafe { self.slot.index(self.core.slots.as_ref()) }
    }

    pub(super) fn issue(self) -> entries::Issued<'a, T, MAX, M, PARTITIONS, P, S> {
        // SAFETY: the unchanged reservation now owns its generation retirement.
        unsafe { self.phase() }
    }

    pub(in crate::depot) fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        // SAFETY: this reservation owns the inactive value storage exclusively.
        unsafe { &mut *self.slot.value_ptr().cast::<mem::MaybeUninit<T>>() }
    }

    pub(in crate::depot) fn install(
        mut self,
        value: T,
    ) -> entries::Busy<'a, T, MAX, M, PARTITIONS, P, S> {
        self.uninit().write(value);
        // SAFETY: the exact reserved value was initialized above.
        unsafe { self.assume_init() }
    }

    /// # Safety
    /// The exact reserved value is initialized and retains no outstanding borrow.
    pub(in crate::depot) unsafe fn assume_init(
        self,
    ) -> entries::Busy<'a, T, MAX, M, PARTITIONS, P, S> {
        let index = self.index();
        unsafe { self.publish(index) }
    }

    /// # Safety
    /// The exact value is initialized without loans, and index names this reservation.
    unsafe fn publish(self, index: links::Index) -> entries::Busy<'a, T, MAX, M, PARTITIONS, P, S> {
        let hold = mem::ManuallyDrop::new(self);
        let pos = hold.core.live.get();
        // SAFETY: this reservation owns the initialized value and proves the
        // next dense position is below capacity. Publish its index before
        // extending the live prefix.
        unsafe {
            hold.core
                .slots
                .tail()
                .get_unchecked(pos as usize)
                .set(mem::MaybeUninit::new(index.raw()));
        }
        hold.core.live.set(pos + 1);
        hold.slot.metadata.position.set(pos);
        hold.slot.metadata.state.set(M::TAKEN);
        entries::Busy {
            plane: hold.plane,
            core: hold.core,
            slot: hold.slot,
        }
    }

    pub(in crate::depot::arena::slab) fn reject(self) {
        drop(self.issue());
    }
}

impl<'a, T, Tag, const MAX: u32, M: entries::Mode, const PARTITIONS: usize, const ROOT: bool>
    slab::Vacant<entries::Pending<'a, T, MAX, M, PARTITIONS>, Tag, ROOT>
{
    pub fn insert(self, value: T) -> key::Handle<Tag, MAX> {
        let key = key::Handle::new(self.entry.slot_index().raw(), self.entry.generation());
        self.commit(value);
        key
    }

    pub(in crate::depot::arena::slab) fn commit(self, value: T) {
        drop(self.entry.install(value));
    }

    pub fn uninit(&mut self) -> &mut mem::MaybeUninit<T> {
        self.entry.uninit()
    }

    pub fn stage(
        mut self,
        value: T,
    ) -> slab::Staged<entries::Installed<'a, T, MAX, M, PARTITIONS>, Tag, ROOT> {
        self.uninit().write(value);
        slab::Staged::new(unsafe { self.entry.assume_init() }.own())
    }
}

impl<'a, T, const MAX: u32, M: entries::Mode, const N: usize> Pending<'a, T, MAX, M, N> {
    pub(in crate::depot::arena::slab) fn stage(
        self,
        value: T,
    ) -> entries::Installed<'a, T, MAX, M, N> {
        self.install(value).own()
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
        self.entry.slot_index().position()
    }

    pub fn key(&self) -> key::Handle<Tag, MAX> {
        let entry = &self.entry;
        key::Handle::new(entry.slot_index().raw(), entry.generation())
    }

    pub fn occupy(
        self,
        value: T,
    ) -> slab::Borrowed<entries::Busy<'a, T, MAX, entries::Interior<RECYCLE>>, Tag> {
        slab::Borrowed::new(self.entry.unissued().install(value))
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
        let pending = self.entry.unissued();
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

    /// # Safety
    /// This exact reservation contains a complete T without outstanding loans
    /// or another destruction or pin obligation.
    pub unsafe fn publish(self) -> (key::Handle<Tag, MAX>, &'a mut T) {
        let index = self.entry.index();
        let entry = unsafe { self.entry.publish(index) };
        let key = key::Handle::new(index.raw(), entry.generation());
        (key, entry.into_mut())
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
        pending.slot.metadata.state.set(slab::State::Reserved);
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
        let slot = self.entry.slot;
        // SAFETY: the exact inactive payload remains exclusive through this owner loan.
        unsafe {
            &mut *std::ptr::addr_of_mut!((*slot.value_ptr()).value).cast::<mem::MaybeUninit<T>>()
        }
    }
}
