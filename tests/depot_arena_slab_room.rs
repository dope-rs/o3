use std::{mem, rc::Rc};

use o3::depot::{
    self,
    arena::slab::{self, Lodged, Store, entries::Exclusive, key::cycle},
    capacity::Count,
    index::Initialized,
    queue::links,
};

struct Held;

type Marked = Store<Rc<u32>, (), { u32::MAX }, 1, Exclusive<false, u8>>;
type Reused = Store<Rc<u32>, (), 1, 1, Exclusive<true>>;

const _: () = {
    assert!(mem::size_of::<Option<links::Index>>() == mem::size_of::<u32>());
    assert!(
        mem::size_of::<slab::raw::Parked<'_, u64, (), { u32::MAX }, Exclusive<false, u8>>>()
            == 2 * mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<Option<slab::raw::Parked<'_, u64, (), { u32::MAX }, Exclusive<false, u8>>>>()
            == 2 * mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<slab::raw::Vacant<'_, u64, (), 1, Exclusive<true>>>()
            == 2 * mem::size_of::<usize>()
    );
};

fn proven<S>(
    owner: S,
    index: links::Index,
) -> depot::raw::Proof<(S, links::Index), Initialized<Held>> {
    unsafe { depot::raw::Proof::new((owner, index)) }
}

fn fill<const RECYCLE: bool, L: Copy + Eq, const MAX: u32>(
    store: &mut Store<Rc<u32>, (), MAX, 1, Exclusive<RECYCLE, L>>,
    value: &Rc<u32>,
) -> links::Index
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    let index = store.next().expect("room");
    let vacant = unsafe { slab::raw::Vacant::from_next(store, index) };
    assert_eq!(vacant.index(), index);
    vacant.insert(value.clone());
    index
}

#[test]
fn next_is_the_slot_taken() {
    let empty = Store::<u32>::try_new(Count::EMPTY).expect("empty extent");
    assert_eq!(empty.next(), None);

    let mut store = Store::<u32>::try_new(Count::new(3)).expect("three slots");
    let mut taken = Vec::new();
    while let Some(index) = store.next() {
        assert_eq!(store.try_ready(), Ok(()));
        let vacant = unsafe { slab::raw::Vacant::from_next(&mut store, index) };
        assert_eq!(vacant.index(), index);
        let key = vacant.insert(index.raw());
        assert_eq!(key.index(), index.raw());
        taken.push(key);
    }
    assert_eq!(taken.len(), 3);
    assert_eq!(store.try_ready(), Err(slab::Vacancy::Full));
    assert_eq!(store.len(), Count::new(3));

    assert_eq!(store.remove(taken[1]), Some(taken[1].index()));
    assert_eq!(store.next().map(links::Index::raw), Some(taken[1].index()));
    let safe = store.insert(9).expect("the same head");
    assert_eq!(safe.index(), taken[1].index());
    assert_eq!(store.next(), None);
}

#[test]
fn next_ends_with_identity() {
    let mut store = Store::<u32, (), 2>::try_new(Count::new(1)).expect("one slot");
    for round in 0..2 {
        let index = store.next().expect("identity left");
        let key = unsafe { slab::raw::Vacant::from_next(&mut store, index) }.insert(round);
        assert_eq!(store.remove(key), Some(round));
    }
    assert_eq!(store.next(), None);
    assert_eq!(store.try_ready(), Err(slab::Vacancy::IdentityExhausted));
}

#[test]
fn reused_never_retires() {
    let value = Rc::new(7);
    let mut store = Reused::try_new(Count::new(2)).expect("two slots");
    for _ in 0..1000 {
        let index = fill(&mut store, &value);
        assert_eq!(Rc::strong_count(&value), 2);
        assert_eq!(
            *slab::raw::Position::from(proven(&store, index)).read(),
            value
        );
        *slab::raw::Occupied::from_live(proven(&mut store, index)).into_mut() = Rc::new(8);
        assert_eq!(Rc::strong_count(&value), 1);
        let gone = slab::raw::Occupied::from_live(proven(&mut store, index)).remove();
        assert_eq!(*gone, 8);
        assert_eq!(store.next(), Some(index));
    }
    assert_eq!(store.remaining(), Count::new(2));
    assert_eq!(store.try_ready(), Ok(()));

    let first = fill(&mut store, &value);
    let second = fill(&mut store, &value);
    assert_ne!(first, second);
    assert_eq!(store.next(), None);
    assert_eq!(store.try_ready(), Err(slab::Vacancy::Full));
    assert!(matches!(
        store.lodged(first.raw()),
        Some(Lodged::Occupied(found)) if Rc::ptr_eq(found, &value)
    ));
    assert!(store.lodged(2).is_none());
    drop(store);
    assert_eq!(Rc::strong_count(&value), 1);
}

#[test]
fn parked_phase_round_trip() {
    let value = Rc::new(1);
    let mut store = Marked::try_new(Count::new(2)).expect("two slots");
    assert!(store.lodged(0).is_none());
    assert!(Lodged::at(&mut store, 0).is_none());
    let index = fill(&mut store, &value);

    let Some(Lodged::Occupied(occupied)) = Lodged::at(&mut store, index.raw()) else {
        panic!("occupied after insert");
    };
    let mut parked = occupied.park(3);
    assert!(Rc::ptr_eq(parked.get(), &value));
    *parked.get_mut() = value.clone();
    drop(parked);
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Parked(found, 3)) if Rc::ptr_eq(found, &value)
    ));
    assert_eq!(store.len(), Count::new(1));
    assert_ne!(store.next(), Some(index));

    let Some(Lodged::Parked(mut parked, 3)) = Lodged::at(&mut store, index.raw()) else {
        panic!("parked with its mark");
    };
    parked.set(5);
    drop(parked);
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Parked(_, 5))
    ));

    let listed = slab::raw::Parked::from_live(proven(&mut store, index)).list();
    assert!(Rc::ptr_eq(listed.get(), &value));
    drop(listed);
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Occupied(_))
    ));

    slab::raw::Occupied::from_live(proven(&mut store, index))
        .park(9)
        .discard();
    assert_eq!(Rc::strong_count(&value), 1);
    assert!(store.lodged(index.raw()).is_none());
    assert_eq!(store.next(), Some(index));
    assert!(store.is_empty());
}

#[test]
fn parked_values_are_owned() {
    let value = Rc::new(2);
    let mut store = Marked::try_new(Count::new(3)).expect("three slots");
    let first = fill(&mut store, &value);
    let second = fill(&mut store, &value);
    let third = fill(&mut store, &value);
    assert_eq!(Rc::strong_count(&value), 4);

    let _ = slab::raw::Occupied::from_live(proven(&mut store, first)).park(1);
    let _ = slab::raw::Occupied::from_live(proven(&mut store, second)).park(2);
    let gone = slab::raw::Parked::from_live(proven(&mut store, second)).remove();
    assert!(Rc::ptr_eq(&gone, &value));
    drop(gone);
    assert_eq!(Rc::strong_count(&value), 3);
    *slab::raw::Parked::from_live(proven(&mut store, first)).into_mut() = Rc::new(4);
    assert_eq!(Rc::strong_count(&value), 2);
    assert!(matches!(
        store.lodged(first.raw()),
        Some(Lodged::Parked(found, 1)) if **found == 4
    ));
    assert!(matches!(
        store.lodged(third.raw()),
        Some(Lodged::Occupied(_))
    ));
    assert_eq!(store.len(), Count::new(2));
    drop(store);
    assert_eq!(Rc::strong_count(&value), 1);
}

#[test]
fn unmarked_never_parks() {
    let value = Rc::new(5);
    let mut store = Store::<Rc<u32>, (), 1>::try_new(Count::new(2)).expect("two slots");
    assert!(store.lodged(0).is_none());
    assert!(store.lodged(2).is_none());

    let reserved = unsafe { slab::raw::Vacant::try_reserve(&store) }.expect("free slot");
    let index = reserved.index();
    assert!(store.lodged(index.raw()).is_none());
    let key = reserved.insert(value.clone());
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Occupied(found)) if Rc::ptr_eq(found, &value)
    ));
    let Some(Lodged::Occupied(occupied)) = Lodged::at(&mut store, index.raw()) else {
        panic!("occupied slot");
    };
    assert!(Rc::ptr_eq(occupied.into_mut(), &value));

    assert!(store.remove(key).is_some());
    assert_eq!(store.remaining(), Count::new(1));
    assert!(store.lodged(index.raw()).is_none());
    assert!(Lodged::at(&mut store, index.raw()).is_none());
}

#[test]
fn exact_needs_listed_key() {
    let value = Rc::new(6);
    let mut wide = Marked::try_new(Count::new(3)).expect("three slots");
    let mut foreign = Vec::new();
    while let Some(index) = wide.next() {
        let vacant = unsafe { slab::raw::Vacant::from_next(&mut wide, index) };
        foreign.push(vacant.insert(value.clone()));
    }
    assert_eq!(foreign.len(), 3);

    let mut store = Marked::try_new(Count::new(2)).expect("two slots");
    let index = store.next().expect("room");
    let key = unsafe { slab::raw::Vacant::from_next(&mut store, index) }.insert(value.clone());
    assert_eq!(key.exact(&store), Some(index));
    let exact = foreign.iter().filter_map(|other| other.exact(&store));
    assert_eq!(exact.collect::<Vec<_>>(), [index]);

    let parked = slab::raw::Occupied::from_live(proven(&mut store, index)).park(4);
    drop(parked);
    assert_eq!(key.exact(&store), None);
    let listed = slab::raw::Parked::from_live(proven(&mut store, index)).list();
    drop(listed);
    assert_eq!(key.exact(&store), Some(index));

    drop(slab::raw::Occupied::from_live(proven(&mut store, index)).remove());
    assert_eq!(key.exact(&store), None);
    assert_eq!(fill(&mut store, &value), index);
    assert_eq!(key.exact(&store), None);
}
