pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, cell::Cell, hint, mem, num::NonZero, ops, pin::pin, ptr};

use common::{
    Counted,
    alloc::system::Tracker,
    depot::arena::slab::external::{Occupy as _, Slots},
};
use o3::depot::arena::slab::entries::Interior;
use o3::depot::{
    self,
    arena::slab::{
        self, external,
        key::{Generation, Parts},
        raw::Occupied,
    },
    capacity::{self, Count},
};
use o3::mem::slot;

#[test]
fn staging_is_unpublished() {
    let slab = (slab::Store::<u32, (), { u32::MAX }, 1, Interior>::try_new(Count::new(1)))
        .expect("the cell slab must admit one slot");
    assert_eq!(slab.capacity(), 1);
    let vacancy = slab::raw::Vacant::try_from(&slab).expect("the initial slot is vacant");
    let mut staged = vacancy.stage(3);
    let key = staged.key();
    assert!(slab.entry(key.parts()).is_none());
    *staged.get_mut() = 5;
    staged.publish();
    let entry = (slab.entry(key.parts())).expect("publishing exposes the exact generation");
    assert_eq!(*entry.get(), 5);
    entry.discard();
    let vacancy = slab::raw::Vacant::try_from(&slab).expect("discard restores the physical slot");
    let key = {
        let mut staged = vacancy.stage(11);
        assert_eq!(*staged.get_mut(), 11);
        staged.key()
    };
    assert!(slab.entry(key.parts()).is_none());
    assert_eq!(slab.len(), o3::depot::capacity::Count::EMPTY);
    let vacancy = slab::raw::Vacant::try_from(&slab).expect("cancelled staging restores capacity");
    assert!((vacancy.insert(13).generation()) != (key.generation()));
}

#[test]
fn reuse_and_capacity() {
    let mut slab = slab::Store::<&str>::try_new(Count::new(3)).expect("three slots");
    let first = slab.insert("a").expect("first slot");
    let old = slab.insert("b").expect("second slot");
    let last = slab.insert("c").expect("third slot");
    assert!(slab.is_full());
    assert_eq!(slab.insert("overflow"), Err("overflow"));

    assert_eq!(slab.remove(old), Some("b"));
    assert!(!slab.is_full());
    let next = slab.insert("B").expect("removed slot");
    assert!(slab.is_full());
    assert_eq!(next.index(), old.index());
    assert!(next.generation() != old.generation());
    assert!(slab.try_position(old).is_err());
    assert_eq!(slab.remove(old), None);
    let position = slab.try_position(next);
    assert_eq!(position.map(|position| *position.read()).ok(), Some("B"));
    {
        let mut entry = Occupied::at(&mut slab, last.index()).expect("last slot");
        assert_eq!(entry.key(), last);
        *entry.get_mut() = "C";
    }
    assert_eq!(slab.remove(first), Some("a"));
    assert!(slab.values().copied().eq(["B", "C"]));
    assert_eq!(slab.remove(last), Some("C"));
}

#[test]
fn range_stays_partitioned() {
    let mut slab = slab::Store::<u32>::try_new(Count::new(6)).expect("six slots");
    let first = slab::raw::Vacant::at(&mut slab, 2)
        .expect("slot two")
        .insert(2);
    let second = slab::raw::Vacant::at(&mut slab, 3)
        .expect("slot three")
        .insert(3);
    assert!(slab::raw::Vacant::at(&mut slab, 2).is_none());
    assert!(slab::raw::Vacant::at(&mut slab, 6).is_none());
    assert_eq!(slab.remove(first), Some(2));
    assert_eq!(slab.remove(second), Some(3));

    let mut ranged =
        external::Exclusive::<u32, Generation>::try_new(Count::new(6)).expect("six slots");
    let mut fill = |range: ops::Range<u32>| {
        let vacant = ranged.try_grant_in(range)?.reserve();
        let index = vacant.key().index();
        vacant.commit(index);
        Ok::<_, slab::Vacancy>(index)
    };
    assert!(matches!(fill(2..3), Ok(2)));
    assert!(matches!(fill(3..4), Ok(3)));
    assert!(matches!(fill(2..5), Ok(4)));
    assert!(matches!(fill(2..4), Err(slab::Vacancy::Full)));
    assert!(matches!(fill(5..5), Err(slab::Vacancy::Full)));
    assert!(matches!(fill(5..u32::MAX), Ok(5)));
    assert!(matches!(fill(5..u32::MAX), Err(slab::Vacancy::Full)));
    assert!(matches!(fill(6..u32::MAX), Err(slab::Vacancy::Full)));
}

#[test]
fn parts_track_generation() {
    const MAX: u32 = 7;

    assert!(Generation::<MAX>::MIN.checked_add(MAX).is_none());
    let epoch = (Generation::<MAX>::MIN.checked_add(MAX - 1)).expect("maximum generation is valid");
    let edge = Parts::new(u32::MAX, epoch);
    assert_eq!(edge.index(), u32::MAX);
    assert!((edge.generation()) == (epoch));
    assert_eq!(edge.into_raw().get(), 0x0000_0007_ffff_ffff);
    assert!((Parts::from_raw(edge.into_raw())) == (Some(edge)));
    assert!(Parts::<MAX>::from_raw(NonZero::<u64>::MIN).is_none());
    let beyond = NonZero::new(8_u64 << 32).expect("nonzero generation");
    assert!(Parts::<MAX>::from_raw(beyond).is_none());
    const FIRST: Parts<MAX> = Parts::new(0, Generation::<MAX>::MIN);
    assert_eq!(FIRST.index(), 0);
    assert_eq!(FIRST.generation().get(), 1);
}

#[unsafe(export_name = "external_proof_read")]
fn read(entry: &external::Occupied<'_, u64, Generation>) -> u64 {
    *entry.get()
}

#[unsafe(export_name = "external_proof_write")]
fn write(entry: &mut external::Occupied<'_, u64, Generation>, value: u64) {
    *entry.get_mut() = value;
}

#[test]
fn lookup_retains_storage() {
    assert_eq!(
        mem::size_of::<external::Occupied<'_, u64, Generation>>(),
        16
    );
    assert_eq!(
        mem::size_of::<Option<external::Occupied<'_, u64, Generation>>>(),
        16
    );
    let (built, cold) = Tracker::measure(|| {
        external::Exclusive::<u64, Generation>::try_new(capacity::Count::new(4))
    });
    let mut slab = (built).expect("four external slots must allocate");
    assert_eq!(cold, [1, 112, 0, 0]);
    let grant = (slab.try_grant_in(3..4)).expect("the last slot must be vacant");
    let key = {
        let vacant = grant.reserve();
        let key = vacant.key();
        vacant.commit(0);
        key
    };
    Tracker::assert_idle(|| {
        let entry = slab.try_occupied(key);
        let mut entry = entry.expect("external key must retain its original logical generation");
        for value in 0..1024 {
            write(hint::black_box(&mut entry), value);
            assert_eq!(read(hint::black_box(&entry)), value);
        }
        assert_eq!(entry.remove(), 1023);
    });
    let ((), freed) =
        Tracker::measure(move || assert_eq!(slab.len(), o3::depot::capacity::Count::EMPTY));
    assert_eq!(freed, [0, 0, 1, 112]);
}

#[test]
fn retains_detached_owner() {
    let drops = Cell::new(Some(0));
    let mut slab = (external::Exclusive::<(u32, _), Generation>::try_new(capacity::Count::new(1)))
        .expect("one external slot must allocate");
    Tracker::assert_idle(|| {
        let vacant = slab.try_grant_in(0..1).expect("initial slot").reserve();
        let first = vacant.key();
        vacant.commit((1, Counted(&drops)));
        let entry = slab.try_occupied(first).expect("initialized slot");
        let address = ptr::from_ref(entry.get());
        let mut retired = entry.retire();
        assert_eq!(ptr::from_mut(retired.get_mut()).cast_const(), address);
        retired.get_mut().0 = 5;
        let mut retired = retired.into_uninit();
        assert_eq!(retired.get_mut().as_ptr(), address);
        // SAFETY: retirement retained this exact initialized payload without reading it.
        drop(unsafe { slot::raw::Adopt::occupied(retired.get_mut().as_mut_ptr()) });
        assert_eq!(drops.get(), Some(1));
        drop(retired);
        assert_eq!(slab.len(), capacity::Count::EMPTY);

        let vacant = slab.try_grant_in(0..1).expect("retired slot").reserve();
        let second = vacant.key();
        assert_eq!(second.index(), first.index());
        assert_eq!(second.generation().get(), first.generation().get() + 1);
        vacant.commit((2, Counted(&drops)));
        assert!(slab.occupied(first).is_none());
        drop(slab.try_occupied(second).expect("second slot").retire());
        assert_eq!(drops.get(), Some(2));

        let vacant = slab
            .try_grant_in(0..1)
            .expect("second retirement")
            .reserve();
        let third = vacant.key();
        vacant.commit((3, Counted(&drops)));
        let owner = slab
            .try_occupied(third)
            .expect("third slot")
            .retire()
            .into_uninit();
        drop(owner);
        assert_eq!(drops.get(), Some(2));

        let vacant = slab.try_grant_in(0..1).expect("disarmed slot").reserve();
        let fourth = vacant.key();
        assert_eq!(fourth.generation().get(), third.generation().get() + 1);
        vacant.commit((4, Counted(&drops)));
        mem::forget(slab.try_occupied(fourth).expect("fourth slot").retire());
        assert_eq!(slab.len(), capacity::Count::EMPTY);
        assert!(matches!(slab.try_grant_in(0..1), Err(slab::Vacancy::Full)));
    });
    drop(slab);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn drops_dense_in_place() {
    let drops = Cell::new(Some(0));
    let mut slab =
        external::Exclusive::<_, Generation>::try_new(Count::new(3)).expect("three physical slots");
    let keys: [_; 3] = array::from_fn(|index| {
        let slot = slab.try_grant_in(0..3).expect("fresh slot").reserve();
        let key = slot.key();
        slot.commit((index, mem::ManuallyDrop::new(Counted(&drops))));
        key
    });
    let mut removed = slab.try_occupied(keys[0]).expect("first resident").remove();
    // SAFETY: the removed owner remains initialized and is destroyed exactly once.
    unsafe { mem::ManuallyDrop::drop(&mut removed.1) };
    let mut dense = slab.iter_mut();
    for expected in [2, 1] {
        let value = dense.next().expect("dense resident");
        assert_eq!(value.0, expected);
        // SAFETY: each unique resident stays initialized until this one destruction.
        unsafe { mem::ManuallyDrop::drop(&mut value.1) };
    }
    assert!(dense.next().is_none());
    drop(dense);
    drop(slab);
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn drops_before_recycle() {
    let drops = Cell::new(Some(0));
    let mut owner =
        pin!(slab::Pinned::<_, (), 2>::try_new(Count::new(1)).expect("one pinned slot"));
    let key = slab::raw::Anchored::vacant(owner.as_mut())
        .expect("vacant slot")
        .insert(Counted(&drops));
    let mut entry = slab::raw::Anchored::at(owner.as_mut(), key.parts()).expect("pinned value");
    // SAFETY: the pinned value is destroyed in place; its loan ends before recycling.
    unsafe {
        ptr::drop_in_place(entry.value().get_unchecked_mut());
        entry.release();
    }
    assert_eq!(drops.get(), Some(1));
    assert!(slab::raw::Anchored::at(owner.as_mut(), key.parts()).is_none());
    let next = slab::raw::Anchored::vacant(owner.as_mut())
        .expect("returned slot")
        .insert(Counted(&drops));
    assert_eq!(next.index(), key.index());
    assert_eq!(next.generation().get(), key.generation().get() + 1);
    slab::raw::Anchored::at(owner.as_mut(), next.parts())
        .expect("replacement")
        .discard();
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn allocated_tracks_state() {
    use o3::depot::arena::slab::{external::errors::Lookup, lookup};

    let stored =
        Slots::<u32, Generation>::try_new(capacity::Count::new(1)).expect("one physical slot");
    // SAFETY: stored owns the one-element allocation and zero selects its backing slot.
    let place = unsafe { depot::raw::Proof::new((&*stored, 0)) };
    let vacant = stored.vacancy().expect("initial reservation");
    assert!(matches!(
        external::Occupied::allocated(place),
        Err(lookup::Error::Reserved { index: 0 })
    ));
    let key = vacant.insert(31);

    // SAFETY: the same retained allocation still owns physical position zero.
    let place = unsafe { depot::raw::Proof::new((&*stored, 0)) };
    let mut current = stored.try_entry(key).expect("live identity");
    assert!(matches!(
        external::Occupied::allocated(place),
        Err(lookup::Error::Busy {
            index: 0,
            borrow: ()
        })
    ));
    assert!(matches!(
        stored.try_entry(key),
        Err(Lookup::Physical {
            key: seen,
            cause: lookup::Error::Busy { index: 0, borrow: () },
        }) if seen == key
    ));
    let value = current.get_mut();
    assert_eq!(*value, 31);
    *value += 7;
    assert_eq!(current.remove(), 38);

    // SAFETY: removing the payload preserves stored's immutable backing allocation.
    let place = unsafe { depot::raw::Proof::new((&*stored, 0)) };
    let fresh = external::Vacant::allocated(place)
        .expect("recycled physical position")
        .insert(47);
    assert_eq!(fresh.index(), key.index());
    assert!(matches!(stored.try_entry(key),
        Err(Lookup::Generation { key: old, actual })
            if old == key && actual == fresh.generation()
    ));
    // SAFETY: stored still owns the exact admitted position after logical replacement.
    let place = unsafe { depot::raw::Proof::new((&*stored, 0)) };
    assert!(
        matches!(external::Occupied::try_bound(place, key.generation()),
            Err(Lookup::Generation { key: old, actual })
                if old == key && actual == fresh.generation())
    );
    assert_eq!(
        stored.try_entry(fresh).expect("fresh identity").remove(),
        47
    );
    assert!(stored.is_empty());
}
