pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, ptr};

use common::{
    alloc::system::Tracker,
    depot::arena::slab::{Aligned, Sent, Slot, Tag},
};
use o3::base::num::raw::Word as _;
use o3::depot::{
    self,
    arena::slab::{
        self, Store,
        entries::{Exclusive, Interior},
        raw::{Occupied, Parked, Vacant},
    },
    capacity::Count,
    index::Initialized,
    queue::links,
};

#[test]
fn identity_follows_insert() {
    let mut table = Store::<u8, Tag, 3>::try_new(Count::new(1)).expect("one slot");
    drop(Vacant::try_new(&mut table).expect("unused vacancy"));
    let first = table.insert(1).expect("vacant exclusive slot");
    assert_eq!(first.generation().get(), 1);
    assert_eq!(table.remove(first), Some(1));

    let stale = {
        let vacant = Vacant::try_new(&mut table).expect("reusable slot");
        assert_eq!(vacant.index().raw(), first.index());
        let staged = vacant.stage(0);
        assert_eq!(*staged.get(), 0);
        staged.key()
    };
    assert_eq!(stale.generation().get(), 2);
    let live = table.insert(2).expect("discarded staging");
    assert_eq!(stale.index(), live.index());
    assert_eq!(live.generation().get(), 3);
    assert!(Occupied::try_new(&mut table, stale).is_err());
    assert!(matches!(Occupied::try_new(&mut table, live), Ok(entry) if *entry.get() == 2));
}

#[test]
fn keeps_allocation_layout() {
    type Staged = Occupied<'static, u64, (), { u32::MAX }, Exclusive, 1, true, true>;
    type Marked = Parked<'static, u64, (), { u32::MAX }, Exclusive<false, u8>>;
    type Reused = Vacant<'static, u64, (), 1, Exclusive<true>>;
    let pair = size_of::<[usize; 2]>();
    niche::<Marked>(pair);
    assert_eq!(size_of::<Reused>(), pair);
    niche::<Store<u64>>(32);
    assert_eq!(size_of::<Vacant<'static, u64>>(), 16);
    niche::<Vacant<'static, u64, (), { u32::MAX }, Interior>>(16);
    assert_eq!(size_of::<Staged>(), 16);
    assert_eq!(size_of::<slab::Entry<'static, u64>>(), 24);
    let sequence = [0u64, 1, 2, 3, 4, 5, 6, 7, 8];
    for count in [0, 1, 3, 8] {
        extent(&sequence[..=count], (count * 28 + 7) & !7);
    }
    extent(&[0, 1, 2, 3].map(Aligned), 448);
}

fn niche<T>(bytes: usize) {
    assert_eq!(size_of::<T>(), bytes);
    assert_eq!(size_of::<Option<T>>(), bytes);
}

fn extent<T: Copy + Eq>(sequence: &[T], bytes: usize) {
    let count = sequence.len() - 1;
    let calls = usize::from(count != 0);
    let (built, cold) = Tracker::measure(|| Store::<T>::try_new(Count::new(count as u32)));
    assert_eq!(cold, [calls, bytes, 0, 0]);
    let mut table = built.expect("slab allocation");
    Tracker::assert_idle(|| {
        for &value in &sequence[..count] {
            assert!(table.insert(value).is_ok());
        }
        for (index, entry) in table.entries().enumerate() {
            let mut entry = into_occupied(entry).expect("initialized slot");
            let value = entry.get_mut();
            assert!(ptr::from_mut(value).is_aligned());
            assert!(*value == sequence[index]);
            *value = sequence[index + 1];
        }
        let actual = table
            .entries()
            .map(|entry| *into_occupied(entry).expect("resident").get());
        assert!(actual.eq(sequence[1..].iter().copied()));
    });
    let freed = Tracker::begin();
    drop(table);
    freed.assert_freed(calls, bytes);
}

#[test]
fn keeps_disjoint_slots() {
    let mut table = Store::<u64>::try_new(Count::new(4)).expect("four slots");
    let old = table.insert(11).expect("first slot");
    let next = Tracker::assert_idle(|| {
        let mut entries = table.entries();
        let mut occupied = entries
            .next()
            .and_then(into_occupied)
            .expect("first resident");
        let [a, b, c] = array::from_fn(|_| match entries.next() {
            Some(slab::Entry::Vacant(entry)) => entry,
            _ => panic!("vacancy"),
        });
        assert!(entries.next().is_none());
        drop(b);
        *occupied.get_mut() = 22;
        let next = c.insert(33);
        drop(a);
        next
    });
    for (key, value) in [(old, 22), (next, 33)] {
        assert!(matches!(Occupied::try_new(&mut table, key), Ok(entry) if *entry.get() == value));
    }
    table.insert(44).expect("returned reservation");
    table.insert(55).expect("returned reservation");
    assert_eq!(table.insert(66), Err(66));
}

#[test]
fn remove_sees_busy_slot() {
    let slab = Store::<u32, (), { u32::MAX }, 1, Interior>::try_new(Count::new(1)).expect("slot");
    let key = Vacant::try_from(&slab).expect("empty slab").insert(42);
    let address = {
        let mut entry = slab.entry(key.parts()).expect("inserted slot");
        assert!(slab.entry(key.parts()).is_none());
        let value = entry.get_mut();
        *value = 999;
        ptr::from_mut(value)
    };
    assert_eq!(slab.len(), Count::new(1));
    let mut entry = slab.entry(key.parts()).expect("released borrow");
    assert_eq!(ptr::from_mut(entry.get_mut()), address);
    assert_eq!(entry.remove(), 999);
    assert_eq!(slab.len(), Count::EMPTY);
}

// SAFETY: the fixture retains its just-inserted slot's exclusive owner.

#[test]
fn retains_owner_and_plane() {
    let mut table = Store::<u64>::try_new(Count::new(1)).expect("one slot");
    let key = table.insert(17).expect("vacant slot");
    let mut context = 29;
    let (value, observed) = Tracker::assert_idle(|| {
        let live = unsafe {
            depot::raw::Proof::<_, Initialized<Sent>>::initialized((Slot::new(&mut table), key))
        };
        // SAFETY: this shared view retains the original slab and the same initialized slot and plane.
        let index = unsafe { links::Index::from_offset(live.key().index() as usize) };
        let read = unsafe {
            depot::raw::Proof::<_, Initialized<Sent>>::initialized((live.source().owner(), index))
        };
        let read = slab::raw::Position::from(read).read();
        assert_eq!(*read, 17);
        // SAFETY: this splits the retained root without changing its slot or plane.
        let (owner, _) = live.into_inner();
        let live = unsafe { depot::raw::Proof::initialized((owner.into_owner(), index)) };
        let mut slot = Occupied::from_live::<Sent>(live);
        assert_eq!(*slot.get(), 17);
        *slot.get_mut() = 43;
        context += 1;
        let observed = slot.key();
        let (vacant, value) = slot.take();
        (vacant.occupy(value).remove(), observed)
    });
    assert_eq!((value, context), (43, 30));
    assert!(observed == key);
    assert_eq!(table.len(), Count::EMPTY);
    assert!(Occupied::try_new(&mut table, key).is_err());
    let reused = table.insert(71).expect("released slot");
    assert_eq!(reused.index(), key.index());
    assert!(reused.generation() != key.generation());
    assert!(matches!(Occupied::try_new(&mut table, reused), Ok(entry) if *entry.get() == 71));
}

fn into_occupied<T>(
    entry: slab::Entry<'_, T>,
) -> Option<Occupied<'_, T, (), { u32::MAX }, Exclusive, 1, false>> {
    match entry {
        slab::Entry::Occupied(entry) => Some(entry),
        _ => None,
    }
}
