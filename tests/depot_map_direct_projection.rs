pub mod common;

use std::iter;

use common::{
    alloc::system::Tracker,
    depot::{index::identity::Id, map::Select},
};
use o3::depot::{
    map::{
        Entry, Plan,
        keyed::exact::{self, Index as _, Slot, phase},
    },
    raw::Proof,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_key_and_plane() {
    let mut table = (exact::Table::<Id<'_>, u64>::try_new(Plan::fixed::<1>()))
        .expect("direct table must allocate");
    let key = Id::try_new(0, 7).expect("identity components fit");
    let first = (table.entry(key).ok().and_then(Select::vacant))
        .expect("initial direct slot must be vacant");
    let mut count = 5_usize;
    let (seat, caller) = (first.insert(31), &mut count);
    let observed = Tracker::assert_idle(|| {
        let peer =
            exact::Row::peer(unsafe { Proof::initialized((seat.root().rows(), key.index())) });
        assert_eq!(peer.key(), key);
        assert_eq!(peer.as_ptr(), seat.as_ptr());
        assert_eq!(*seat.get(), 31);
        let mut vacant = seat.into_uninit();
        assert!(vacant.root().is_empty());
        let value = unsafe { vacant.get_mut().assume_init_read() };
        assert_eq!(value, 31);
        *caller += 1;
        vacant.insert(value + 11).key()
    });
    assert_eq!((observed, count), (key, 6));
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(key), Some(&42));
    assert!(
        table
            .entry(Id::try_new(0, 8).expect("identity components fit"))
            .ok()
            .and_then(Select::occupied)
            .is_none()
    );
    assert!(
        table
            .entry(Id::try_new(1, 7).expect("identity components fit"))
            .ok()
            .and_then(Select::occupied)
            .is_none()
    );
    let slot = (table.entry(key).ok().and_then(Select::occupied))
        .expect("restored identity must remain occupied");
    assert_eq!(slot.into_inner(), 42);
    assert!(table.is_empty());
    assert!(table.get(key).is_none());
    assert_eq!(size_of::<Slot<'_, Id<'_>, u64, (), phase::Occupied>>(), 24);
    assert_eq!(
        size_of::<Option<Slot<'_, Id<'_>, u64, (), phase::Occupied>>>(),
        24
    );
    assert_eq!(size_of::<Slot<'_, Id<'_>, u64, (), phase::Vacant>>(), 24);
    assert_eq!(
        size_of::<Option<Slot<'_, Id<'_>, u64, (), phase::Vacant>>>(),
        24
    );
}

#[test]
fn reports_observed_slot() {
    let mut table =
        exact::Table::<Id<'_>, u64>::try_new(Plan::fixed::<2>()).expect("table allocates");
    let key = Id::try_new(0, 1).expect("identity components fit");
    let stale = Id::try_new(0, 2).expect("identity components fit");
    assert!(table.values().next().is_none());
    {
        let occupied = table
            .entry(key)
            .ok()
            .and_then(Select::vacant)
            .expect("vacant slot")
            .insert(7);
        assert!(occupied.key() == key);
        assert_eq!(*occupied.get(), 7);
    }

    Tracker::assert_idle(|| {
        assert!(matches!(
            table.entry(key),
            Ok(Entry::Occupied(occupied))
                if occupied.key() == key && *occupied.get() == 7
        ));
        assert_eq!(table.get(stale), None);
        let error = table.entry(stale).err().expect("occupied slot");
        assert!(matches!(
            error,
            exact::Refusal::Held { key: actual, stored }
                if actual == stale && stored == key
        ));
        let wanted = Id::try_new(2, 3).expect("identity components fit");
        assert_eq!(table.get(wanted), None);
        let error = table.entry(wanted).err().expect("outside slot");
        assert!(matches!(
            error,
            exact::Refusal::Outside { key, index: 2, limit: 2 } if key == wanted
        ));
        assert_eq!(
            table
                .entry(key)
                .ok()
                .and_then(Select::occupied)
                .expect("occupied slot")
                .into_inner(),
            7
        );
        assert!(table.scan(iter::once(0)).is_none());
        table
            .entry(stale)
            .ok()
            .and_then(Select::vacant)
            .expect("released slot")
            .insert(11);
        assert_eq!(table.get(key), None);
        assert_eq!(table.get(stale), Some(&11));
    });
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(stale), Some(&11));
    assert_eq!(size_of::<exact::Refusal<Id<'_>>>(), 3 * size_of::<usize>());
}

#[test]
fn retains_empty_domain() {
    let mut table = exact::Table::<Id<'_>, u64>::try_new(Plan::fixed::<0>())
        .expect("empty domain allocates no storage");
    let wanted = Id::try_new(0, 1).expect("identity components fit");
    let (error, counts) = Tracker::activity(|| {
        table
            .entry(wanted)
            .err()
            .expect("empty domain has no vacant slot")
    });
    assert!(matches!(
        error,
        exact::Refusal::Outside { key, index: 0, limit: 0 } if key == wanted
    ));
    counts.assert_idle();
    assert!(table.is_empty());
}
