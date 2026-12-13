pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, hint, mem, pin::pin, ptr};

use common::{
    Order,
    alloc::system::Tracker,
    depot::arena::slab::{
        Short,
        external::{Pinned, Slots},
    },
};
use o3::base::num;
use o3::depot::arena::slab::entries::Interior;
use o3::depot::{
    self,
    arena::slab::{
        self,
        external::{self, Exclusive, errors::Lookup},
        key::Generation,
        lookup,
        raw::Occupied,
    },
    capacity::{self, Count},
    index::Initialized,
    queue::links,
};
use o3::mem::slot;

#[test]
fn places_and_withdraws() {
    let drops = Cell::new(Some(0));
    let mut slab =
        Exclusive::<(Order<'_>, Option<Order<'_>>), Generation<3>>::try_new(Count::new(1))
            .expect("one slot");
    let vacant = slab.try_grant().expect("initial slot").reserve();
    let rejected = vacant.try_place::<(), _>(|row, seed| {
        let (first, _, _) = row.split(seed);
        let _native = first.insert(Order(&drops, 1));
        Err(7)
    });
    assert_eq!(rejected.err(), Some(7));
    assert_eq!(drops.get(), Some(1));

    let vacant = slab.try_grant().expect("cancelled slot").reserve();
    let key = vacant.key();
    let (entry, address) = vacant
        .try_place::<_, ()>(|row, seed| {
            let (first, second, join) = row.split(seed);
            let native = first.insert(Order(&drops, 2));
            let address = ptr::from_ref(&*native);
            let state = second.insert(Some(Order(&drops, 3)));
            Ok((join.insert(native, state), address))
        })
        .expect("joined fields");
    assert_eq!(entry.key(), key);
    entry.retire().split(|row| {
        let (native, state) = row.split();
        assert!(ptr::eq(&*native, address));
        let session = Option::<slot::Occupied<'_, Order<'_>>>::from(state);
        drop(session.expect("attached session"));
        assert_eq!(drops.get(), Some(13));
    });
    assert_eq!(drops.get(), Some(132));

    let vacant = slab.try_grant().expect("released slot").reserve();
    let next = vacant.key();
    vacant.stage((Order(&drops, 4), None)).publish();
    assert!(matches!(
        slab.try_occupied(key),
        Err(Lookup::Generation { actual, .. }) if actual == next.generation()
    ));
    let current = slab.try_occupied(next).expect("new row");
    current.retire().split(|row| {
        let (_, state) = row.split();
        assert!(Option::<slot::Occupied<'_, Order<'_>>>::from(state).is_none());
    });
    assert_eq!(drops.get(), Some(1324));
}

#[test]
fn pinned_issuance() {
    let drops = Cell::new(0);
    let ((), counts) = Tracker::counts(|| {
        let mut owner = pin!(
            external::Pinned::<_, Generation<3>>::try_new(Count::new(1))
                .expect("one physical slot")
        );
        let mut owner = hint::black_box(owner.as_mut());
        let initial = external::Key::new(0, Generation::<3>::MIN);
        assert!(matches!(
            owner.as_mut().try_occupied(initial),
            Err(Lookup::Physical {
                cause: lookup::Error::Free { index: 0 },
                ..
            })
        ));
        assert!(matches!(
            owner.as_mut().try_occupied(external::Key::new(1, Generation::<3>::MIN)),
            Err(Lookup::Physical { cause: lookup::Error::Index { index: 1, capacity }, .. })
                if capacity == Count::new(1)
        ));
        drop(owner.as_mut().try_grant().expect("cancelled preparation"));
        let grant = owner.as_mut().try_grant().expect("unspent identity");
        assert_eq!(grant.index().raw(), 0);
        let (first, value) = grant.insert(Pinned::new(&drops));
        let value = value.into_value();
        let address = ptr::from_ref(value.as_ref().get_ref());
        value.address.set(address);
        assert_eq!(first, initial);
        assert!(matches!(
            owner.as_mut().try_grant(),
            Err(slab::Vacancy::Full)
        ));
        let value = owner
            .as_mut()
            .try_occupied(first)
            .expect("current identity")
            .into_value();
        assert!(ptr::eq(value.as_ref().get_ref(), address));
        owner
            .as_mut()
            .try_occupied(first)
            .expect("retained identity")
            .discard();
        assert_eq!(drops.get(), 1);

        let (second, value) = owner
            .as_mut()
            .try_grant()
            .expect("recycled slot")
            .insert(Pinned::new(&drops));
        let value = value.into_value();
        value.address.set(ptr::from_ref(value.as_ref().get_ref()));
        assert_eq!(second.generation().get(), 2);
        assert!(matches!(
            owner.as_mut().try_occupied(first),
            Err(Lookup::Generation { key, actual }) if key == first && actual == second.generation()
        ));
        let value = owner
            .as_mut()
            .try_occupied(second)
            .expect("recycled identity")
            .into_value();
        assert!(ptr::eq(value.as_ref().get_ref(), address));
        // SAFETY: the same live index remains under this owner's exclusive pinned loan.
        let live = unsafe {
            depot::raw::Proof::<_, Initialized<()>>::initialized((owner.as_mut(), second.index()))
        };
        let mut retiring = depot::raw::Project::project(live).retire();
        let value = retiring.as_mut_ptr();
        assert!(ptr::eq(value, address));
        // SAFETY: this exclusive slot contains the pinned value at its original address.
        unsafe {
            value.drop_in_place();
            retiring.release();
        }
        assert_eq!(drops.get(), 2);

        let (last, value) = owner
            .as_mut()
            .try_grant()
            .expect("last logical identity")
            .insert(Pinned::new(&drops));
        let value = value.into_value();
        value.address.set(ptr::from_ref(value.as_ref().get_ref()));
        assert_eq!(last.generation().get(), 3);
        assert!(matches!(
            owner.as_mut().try_grant(),
            Err(slab::Vacancy::NoIdentity)
        ));
    });
    assert_eq!(counts, [1, 1]);
    assert_eq!(drops.get(), 3);
}

#[test]
fn partition_ranges() {
    let mut slab =
        Exclusive::<u32, Generation, (), 2>::try_new(Count::new(8)).expect("two partitions");
    let free = slab.try_grant_in(0..4).expect("initial").reserve();
    assert_eq!(free.key().index(), 0);
    drop(free);
    let [_, _, old, _] = [0, 1, 2, 3].map(|index| {
        let entry = slab.try_grant_in(0..4).expect("first partition").reserve();
        let key = entry.key();
        assert_eq!(key.index(), index);
        entry.stage(index).publish();
        key
    });
    assert!(matches!(slab.try_grant_in(0..4), Err(slab::Vacancy::Full)));
    let entry = slab.try_grant_in(4..8).expect("second partition").reserve();
    let other = entry.key();
    assert_eq!(other.index(), 4);
    entry.stage(4).publish();
    let combined = slab.try_grant_in(0..8).expect("combined");
    assert_eq!(combined.reserve().key().index(), 5);

    assert_eq!(slab.try_occupied(old).expect("old entry").remove(), 2);
    let reused = slab.try_grant_in(0..4).expect("recycled");
    assert_eq!(reused.reserve().key().index(), 2);
    let entry = slab
        .occupied_at(other.index())
        .expect("occupied partition slot");
    assert!(entry.key() == other);
    assert_eq!(entry.remove(), 4);
}

#[test]
fn stale_after_wrap() {
    let mut slab = (Exclusive::<u32, Generation<3>>::try_new(capacity::Count::new(1)))
        .expect("one wrapping slab slot must fit");

    let [first, second] = [1, 2].map(|value| {
        let vacant = slab.try_grant().expect("recyclable slot").reserve();
        let key = vacant.key();
        vacant.stage(value).publish();
        assert_eq!(slab.try_occupied(key).expect("live entry").remove(), value);
        key
    });
    let vacant = slab.try_grant().expect("last logical identity").reserve();
    let third = vacant.key();
    vacant.stage(3).publish();

    assert_eq!(first.generation().get(), 1);
    assert_eq!(second.generation().get(), 2);
    assert_eq!(third.generation().get(), 3);
    assert_eq!(first.index(), third.index());
    assert_eq!(slab.get(first), None);
    assert_eq!(slab.get(second), None);
    assert_eq!(slab.get(third), Some(&3));
    assert!(matches!(
        slab.try_grant(),
        Err(o3::depot::arena::slab::Vacancy::NoIdentity)
    ));
    let selected = slab.try_occupied(third).expect("current identity");
    assert_eq!(links::Index::from(&selected).raw(), third.index());
    assert_eq!(selected.remove(), 3);
    assert!(matches!(
        slab.try_grant(),
        Err(o3::depot::arena::slab::Vacancy::NoIdentity)
    ));
}

#[test]
fn exclusive_cancel_epoch() {
    let mut slab = (Exclusive::<u32, Generation<3>, (), 2>::try_new(capacity::Count::new(2)))
        .expect("two exclusive slab slots must fit");
    let index = {
        let free = (slab.try_grant_in(1..2)).expect("the indexed slot must initially be vacant");
        let free = free.reserve();
        let key = free.key();
        assert_eq!(key.generation(), Generation::<3>::MIN);
        hint::black_box(key.index())
    };
    // SAFETY: the reservation came from this slab, whose physical extent survives cancellation.
    let owner =
        external::Occupied::recover(unsafe { depot::raw::Proof::physical(&mut slab, index) })
            .err()
            .expect("the cancelled slot must hand its owner back");
    assert!(owner.occupied_at(hint::black_box(2)).is_none());

    let key = (owner.try_grant_in(1..2)).expect("the cancelled reservation must restore its slot");
    let key = {
        let vacant = key.reserve();
        let key = vacant.key();
        vacant.stage(7).publish();
        key
    };
    assert_eq!(key.generation().get(), 2);
    // SAFETY: replacing the occupant leaves the original slot in the same extent.
    assert!(matches!(
        external::Occupied::recover(unsafe { depot::raw::Proof::physical(&mut slab, index) }),
        Ok(entry) if entry.key() == key
    ));
    let value = slab
        .try_occupied(key)
        .expect("current key remains live")
        .into_mut();
    assert_eq!(*value, 7);
    *value = 9;
    let entry = slab.try_occupied(key).expect("current entry remains live");
    assert_eq!(entry.get(), &9);
}

#[test]
fn shared_physical_key() {
    let slab = Slots::<u32, Generation<3>>::try_new(Count::new(2)).expect("two slots");
    let [first, second] = [1, 2].map(|v| slab.vacancy().expect("fresh").insert(v));
    assert_eq!((first.index(), second.index()), (0, 1));
    let mut survivor = slab.try_entry(second).expect("second slot");
    let loan = survivor.get_mut();
    *loan = 20;
    assert_eq!(slab.try_entry(first).expect("first").remove(), 1);
    assert!(matches!(
        slab.try_entry_at(0),
        Err(lookup::Error::Free { index: 0 })
    ));
    let reused = slab.vacancy().expect("returned slot").insert(3);
    assert_eq!((reused.index(), *loan), (0, 20));
    drop(survivor);
    assert_eq!(slab.try_entry_at(1).expect("survivor").key(), second);
}

#[test]
fn shared_forget() {
    let skipped = Cell::new(Some(0));
    let drops = Cell::new(Some(0));
    let slab = Slots::<_, Generation<3>>::try_new(Count::new(2)).expect("two slots");
    let first = slab
        .vacancy()
        .expect("first slot")
        .insert(common::Counted(&skipped));
    slab.vacancy()
        .expect("second slot")
        .insert(common::Counted(&drops));
    hint::black_box(slab.try_entry(first).expect("first identity")).forget();
    let next = slab
        .vacancy()
        .expect("returned slot")
        .insert(common::Counted(&drops));
    assert_eq!(first.index(), next.index());
    assert!(matches!(
        slab.try_entry(first),
        Err(Lookup::Generation { key, actual }) if key == first && actual == next.generation()
    ));
    drop(slab);
    assert_eq!(skipped.get(), Some(0));
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn shared_transactions() {
    let slab = (Slots::<u32, Generation<4>>::try_new(capacity::Count::new(1)))
        .expect("one shared slot must allocate");
    let first = slab.vacancy().expect("initial slot");
    assert_eq!(first.key().generation(), Generation::<4>::MIN);
    drop(first);
    let first = slab.vacancy().expect("cancelled slot").insert(1);
    assert_eq!(first.generation().get(), 2);
    assert_eq!(slab.try_entry_at(0).expect("published").key(), first);
    assert!(matches!(slab.vacancy(), Err(slab::Vacancy::Full)));
    assert_eq!(slab.try_entry(first).expect("first entry").remove(), 1);
    let free = slab.vacancy().expect("recycled slot");
    let key = free.key();
    let mut staged = free.stage(3);
    assert_eq!(key.generation().get(), 3);
    assert!(matches!(
        slab.try_entry(key),
        Err(Lookup::Physical {
            cause: lookup::Error::Busy { borrow: (), .. },
            ..
        })
    ));
    *staged.get_mut() = 4;
    staged.publish();
    assert_eq!(slab.try_entry_at(0).expect("committed").key(), key);
    assert_eq!(slab.try_entry(key).expect("changed").remove(), 4);
    {
        let free = slab.vacancy().expect("final identity");
        assert!(matches!(slab.vacancy(), Err(slab::Vacancy::NoIdentity)));
        assert_eq!(free.key().generation().get(), 4);
        let mut staged = free.stage(6);
        *staged.get_mut() = 7;
    }
    assert!(slab.is_empty());
    assert!(matches!(slab.vacancy(), Err(slab::Vacancy::NoIdentity)));
}

#[test]
fn shared_reuse() {
    let slab =
        Slots::<u32, Generation<6>>::try_new(Count::new(2)).expect("two shared slots must fit");
    let first = slab.vacancy_at(0).expect("first").insert(1);
    assert_eq!(slab.try_entry(first).expect("live").remove(), 1);
    let vacant = slab.vacancy_at(first.index()).expect("the second identity");
    assert!(matches!(
        slab.vacancy_at(first.index()),
        Err(slab::Vacancy::Full)
    ));
    let stale = [3, 4].map(|epoch| {
        let key = slab
            .vacancy_at(1)
            .expect("the other slot remains available while zero is reserved")
            .insert(epoch);
        assert_eq!(key.generation().get(), epoch);
        assert_eq!(
            slab.try_entry(key).expect("issued neighbor").remove(),
            epoch
        );
        key
    });
    let second = vacant.insert(2);
    assert_eq!(second.generation().get(), 2);
    let mut entry = slab.try_entry(second).expect("held reservation");
    *entry.get_mut() += 1;
    let value = entry.remove();
    assert_eq!(value, 3);
    let third = slab
        .vacancy_at(second.index())
        .expect("reuse")
        .insert(value);
    assert_eq!(third.generation().get(), 5);
    let current = slab.vacancy_at(1).expect("final identity").insert(6);
    assert_eq!(current.generation().get(), 6);
    assert!(matches!(
        slab.vacancy_at(current.index()),
        Err(slab::Vacancy::NoIdentity)
    ));
    for old in stale {
        assert!(matches!(
            slab.try_entry(old),
            Err(Lookup::Generation { key, actual })
                if key == old && actual == current.generation()
        ));
    }
    for (key, value) in [(third, 3), (current, 6)] {
        assert_eq!(slab.try_entry(key).expect("live").remove(), value);
    }
    assert!(slab.is_empty());
    assert!(matches!(slab.vacancy(), Err(slab::Vacancy::NoIdentity)));
}

#[test]
fn checked_lookup() {
    let mut slab = Exclusive::<u32, Generation>::try_new(capacity::Count::new(1))
        .expect("one slot must allocate");
    let outside = external::Key::new(u32::MAX, Generation::MIN);
    assert!(matches!(slab.try_occupied(outside),
        Err(Lookup::Physical { key, cause: lookup::Error::Index { index: u32::MAX, capacity } })
        if key == outside && capacity == capacity::Count::new(1)));
    let vacant = external::Key::new(0, Generation::MIN);
    assert!(matches!(slab.try_occupied(vacant),
        Err(Lookup::Physical { key, cause: lookup::Error::Free { index: 0 } })
        if key == vacant));
    for (value, expected) in [(7, 9), (11, 11)] {
        let slot = slab.try_grant().expect("available").reserve();
        let current = slot.key();
        slot.stage(value).publish();
        if value == 7 {
            assert_eq!(current, vacant);
        } else {
            assert!(matches!(slab.try_occupied(vacant),
                Err(Lookup::Generation { key, actual }) if key == vacant && actual == current.generation()));
        }
        let mut entry = slab.try_occupied(current).expect("live");
        if value == 7 {
            *entry.get_mut() += 2;
        }
        assert_eq!(entry.get(), &expected);
        assert_eq!(entry.remove(), expected);
    }
    let reserved = slab.try_grant().expect("recycled").reserve();
    let pending = reserved.key();
    mem::forget(reserved);
    assert!(matches!(slab.try_occupied(pending),
        Err(Lookup::Physical { key, cause: lookup::Error::Reserved { index: 0 } })
        if key == pending));
}

#[test]
fn advances_past_retired() {
    let mut slab = slab::Store::<u32, Short, 3>::try_new(Count::new(2)).expect("two slots");
    let mut previous = None;
    for value in 1..=3 {
        let key = slab::raw::Vacant::at(&mut slab, 0)
            .expect("slot zero")
            .insert(value);
        assert_eq!(key.generation().get(), value);
        if let Some(old) = previous.replace(key) {
            assert!(Occupied::try_new(&mut slab, old).is_err());
        }
        assert_eq!(slab.remove(key), Some(value));
    }
    assert!(!slab.is_full());
    assert_eq!(
        slab.insert(4)
            .expect("retiring slot zero leaves slot one available")
            .index(),
        1
    );
    assert!(slab.is_full());

    let slab =
        slab::Store::<u32, Short, 3, 1, Interior>::try_new(Count::new(2)).expect("two cell slots");
    let [first, second, _] = [1, 2, 3].map(|value| {
        let key = slab::raw::Vacant::try_from(&slab)
            .expect("recyclable slot")
            .insert(value);
        assert_eq!(key.generation().get(), value);
        let entry = slab.entry(key.parts()).expect("live slot");
        let observed = *entry.get();
        entry.discard();
        assert_eq!(observed, value);
        key
    });
    assert!(!slab.is_full());
    assert!(slab.entry(first.parts()).is_none());
    assert!(slab.entry(second.parts()).is_none());
    assert_eq!(
        slab::raw::Vacant::try_from(&slab)
            .expect("retiring cell slot zero leaves slot one available")
            .insert(4)
            .index(),
        1
    );
    assert!(slab.is_full());
}

#[test]
fn projects_neighbors() {
    let mut slots = Exclusive::<_, num::Epoch>::try_new(Count::new(2)).expect("two slots");
    let [first, second] = [11, 22].map(|value| {
        let reserved = slots.try_grant().expect("logical identity").reserve();
        let index = reserved.index();
        let entry = reserved.stage((index, value)).commit();
        (entry.key(), entry.get().0)
    });
    let context = &mut 0;
    // SAFETY: both entries remain initialized in this exact exclusively borrowed owner.
    let live =
        unsafe { depot::raw::Proof::<_, Initialized<Short>>::initialized((&mut slots, first.1)) };
    let entry = depot::raw::Project::project(live);
    *context = 7;
    // SAFETY: the retained root still owns the other initialized slot.
    let neighbor =
        unsafe { depot::raw::Proof::<_, Initialized<()>>::initialized((&entry, second.1)) };
    let value = depot::raw::Project::project(neighbor);
    assert_eq!((entry.key(), value.1), (first.0, 22));
    entry.into_mut().1 += *context;
    assert_eq!(slots.get(first.0).map(|value| value.1), Some(18));
    assert_eq!(slots.get(second.0).map(|value| value.1), Some(22));
}
