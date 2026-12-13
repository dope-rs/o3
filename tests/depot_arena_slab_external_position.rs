use o3::{
    base::{
        marker::ThreadBound,
        num::{Epoch, bounded},
    },
    depot::{
        arena::slab::external::{Address, Occupied, Paired, Vacant, errors::Lookup},
        capacity::Count,
        heap::keyed,
        map,
    },
};

#[test]
fn retained_position() {
    let cap = Count::new(2);
    let mut owner = Paired::<_, Epoch, (), _>::try_new(cap).expect("paired stores");
    assert!(owner.at(2).is_none());
    let mut selected = owner.at(1).expect("last position");
    let first = Vacant::allocated(selected.slot)
        .expect("first admission")
        .insert(4);
    selected.retry.schedule::<true>(0u32);
    assert!(owner.has_retries());
    let (selected, payload) = owner.pop().expect("pending");
    assert_eq!(payload, 0);
    assert_eq!(selected.retry.index().raw(), 1);
    let live = Occupied::try_bound(selected.slot, first.generation()).expect("original slot");
    assert_eq!(live.remove(), 4);
    assert!(owner.is_empty());
    let next = owner.at(1).expect("reuse");
    let second = Vacant::allocated(next.slot).expect("available").insert(5);
    let stale = owner.at(1).expect("still present");
    assert!(matches!(
        Occupied::try_bound(stale.slot, first.generation()),
        Err(Lookup::Generation { actual, .. }) if actual == second.generation()
    ));
    let index = Address::<4> {
        local: bounded::raw::NonZeroU32::exact::<2>(),
        physical: bounded::raw::NonZeroU32::exact::<4>(),
        thread: ThreadBound::NEW,
    };
    let mut heap = keyed::raw::Table::<_, u32>::try_new(cap).expect("heap");
    let Ok(map::Entry::Vacant(row)) = heap.try_entry(index) else {
        unreachable!("initial")
    };
    row.insert(3);
    let other = Address {
        physical: bounded::raw::NonZeroU32::exact::<3>(),
        ..index
    };
    assert!(matches!(
        heap.try_entry(other),
        Err(keyed::Error::Conflict { requested, current }) if requested == other && current == index
    ));
}
