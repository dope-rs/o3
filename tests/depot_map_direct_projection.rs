pub mod common;

use std::ops::ControlFlow;

use common::{
    alloc::system::Tracker,
    depot::{index::key::Id, map::Sent},
};
use o3::depot::{self, capacity, index::Initialized, map::direct, queue::links, raw::Address as _};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_key_and_plane() {
    let mut table = (direct::Table::<Id<'_>, u64>::try_new(capacity::Count::new(1)))
        .expect("direct table must allocate");
    let key = Id::try_new(0, 7).expect("identity components fit");
    let vacant = (table.select(key).ok().and_then(ControlFlow::continue_value))
        .expect("initial direct slot must be vacant");
    vacant.insert(31);
    let mut count: usize = 5;
    let (observed, delta) = Tracker::measure(|| {
        // SAFETY: the checked insertion initialized this exact key in the retained table.
        let live: depot::raw::Proof<_, Initialized<Sent>> =
            unsafe { depot::raw::Proof::new((&mut table, key)) };
        // SAFETY: this shared projection keeps the original table, initialized slot, and plane.
        let read: depot::raw::Proof<_, Initialized<Sent>> = unsafe {
            let (table, key) = live.as_ref().into_inner();
            depot::raw::Proof::new((
                &**table,
                <links::Index as depot::raw::Word>::from_offset(key.index()),
            ))
        };
        let (value, observed) = direct::Table::project(read);
        assert!(observed == key);
        // SAFETY: the original live table loan still retains this initialized value.
        assert_eq!(unsafe { *value.as_ptr() }, 31);
        // SAFETY: this consumes the same original owner and keeps its caller context and plane.
        let live: depot::raw::Proof<_, Initialized<Sent>> = unsafe {
            let (table, key) = live.into_inner();
            depot::raw::Proof::new((
                (table, &mut count),
                <links::Index as depot::raw::Word>::from_offset(key.index()),
            ))
        };
        let (mut slot, count): (direct::Occupied<'_, Id<'_>, u64, Sent>, _) =
            direct::Occupied::from_live(live);
        let observed = slot.key();
        let value = slot.get_mut() as *mut u64;
        // SAFETY: the parent slot remains owned, and its transition touches metadata only.
        let value = unsafe { &mut *value };
        let vacant: direct::raw::Vacant<'_, Id<'_>, u64, Sent> = slot.into_uninit();
        assert!(vacant.table().is_empty());
        let value = *value + 11;
        *count = count.checked_add(1).expect("caller context increment");
        vacant.insert(value);
        observed
    });
    assert_eq!(delta, [0; 4]);
    assert!((observed, count) == (key, 6));
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(key), Some(&42));
    assert!(
        table
            .select(Id::try_new(0, 8).expect("identity components fit"))
            .ok()
            .and_then(ControlFlow::break_value)
            .is_none()
    );
    assert!(
        table
            .select(Id::try_new(1, 7).expect("identity components fit"))
            .ok()
            .and_then(ControlFlow::break_value)
            .is_none()
    );
    let slot = (table.select(key).ok().and_then(ControlFlow::break_value))
        .expect("restored identity must remain occupied");
    assert_eq!(slot.remove(), 42);
    assert!(table.is_empty());
    assert!(table.get(key).is_none());
    assert_eq!(size_of::<direct::Occupied<'_, Id<'_>, u64, Sent>>(), 16);
    assert_eq!(
        size_of::<Option<direct::Occupied<'_, Id<'_>, u64, Sent>>>(),
        16
    );
    assert_eq!(size_of::<direct::raw::Vacant<'_, Id<'_>, u64, Sent>>(), 16);
    assert_eq!(
        size_of::<Option<direct::raw::Vacant<'_, Id<'_>, u64, Sent>>>(),
        16
    );
}

#[test]
fn reports_observed_slot() {
    let mut table = direct::Table::try_new(capacity::Count::new(2)).expect("table allocates");
    let key = Id::try_new(0, 1).expect("identity components fit");
    let stale = Id::try_new(0, 2).expect("identity components fit");
    assert!(table.entry_at(1).is_none());
    assert!(table.entry_at(2).is_none());
    {
        let occupied = table
            .select(key)
            .expect("direct key must retain its complete identity")
            .continue_value()
            .expect("vacant slot")
            .insert(7);
        assert!(occupied.key() == key);
        assert_eq!(*occupied.get(), 7);
    }

    let ((), counts) = Tracker::measure(|| {
        assert!(matches!(
            table.select(key),
            Ok(ControlFlow::Break(occupied))
                if occupied.key() == key && *occupied.get() == 7
        ));
        assert_eq!(table.get(stale), None);
        let error = table.select(stale).err().expect("occupied slot");
        assert!(matches!(
            error,
            direct::Error::Occupied { key: actual, stored }
                if actual == stale && stored == key
        ));
        let wanted = Id::try_new(2, 3).expect("identity components fit");
        assert_eq!(table.get(wanted), None);
        let error = table.select(wanted).err().expect("outside slot");
        assert!(matches!(
            error,
            direct::Error::Outside { key, index: 2, capacity: 2 } if key == wanted
        ));
        assert_eq!(
            table
                .select(key)
                .expect("admitted key")
                .break_value()
                .expect("occupied slot")
                .remove(),
            7
        );
        assert!(table.key_at(0).is_none());
        table
            .select(stale)
            .expect("admitted key")
            .continue_value()
            .expect("released slot")
            .insert(11);
        assert_eq!(table.get(key), None);
        assert_eq!(table.get(stale), Some(&11));
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(stale), Some(&11));
    assert_eq!(size_of::<direct::Error<Id<'_>>>(), 3 * size_of::<usize>());
}

#[test]
fn retains_empty_domain() {
    let mut table = direct::Table::<Id<'_>, u64>::try_new(capacity::Count::EMPTY)
        .expect("empty domain allocates no storage");
    let wanted = Id::try_new(0, 1).expect("identity components fit");
    let (error, counts) = Tracker::measure(|| {
        table
            .select(wanted)
            .err()
            .expect("empty domain has no vacant slot")
    });
    assert!(matches!(
        error,
        direct::Error::Outside { key, index: 0, capacity: 0 } if key == wanted
    ));
    assert_eq!(counts, [0; 4]);
    assert!(table.is_empty());
}
