use std::rc::Rc;

use o3::depot::{
    self,
    arena::slab::{
        Lodged, Store,
        Vacancy::{Full, NoIdentity},
        entries::Exclusive,
        key::cycle,
        raw::{Occupied, Parked, Position, Vacant},
    },
    capacity::Count,
    index::Initialized,
    queue::links,
};

struct Held;

type Marked = Store<Rc<u32>, (), { u32::MAX }, 1, Exclusive<false, u8>>;
type Reused = Store<Rc<u32>, (), 1, 1, Exclusive<true>>;

fn proven<S>(
    owner: S,
    index: links::Index,
) -> depot::raw::Proof<(S, links::Index), Initialized<Held>> {
    unsafe { depot::raw::Proof::initialized((owner, index)) }
}

fn fill<const RECYCLE: bool, L: Copy + Eq, const MAX: u32>(
    store: &mut Store<Rc<u32>, (), MAX, 1, Exclusive<RECYCLE, L>>,
    value: &Rc<u32>,
) -> links::Index
where
    cycle::Mode<RECYCLE>: cycle::Policy,
{
    let index = store.next().expect("room");
    let vacant = unsafe { Vacant::from_next(store, index) };
    assert_eq!(vacant.index(), index);
    vacant.insert(value.clone());
    index
}

#[test]
fn next_is_the_slot_taken() {
    let empty = Store::<u32>::try_new(Count::EMPTY).expect("empty extent");
    assert_eq!(empty.next(), None);

    let mut store = Store::<u32>::try_new(Count::new(3)).expect("three slots");
    let [_, middle, _] = [(); 3].map(|_| {
        let index = store.next().expect("room");
        assert_eq!(store.try_ready(), Ok(()));
        let vacant = unsafe { Vacant::from_next(&mut store, index) };
        assert_eq!(vacant.index(), index);
        let key = vacant.insert(index.raw());
        assert_eq!(key.index(), index.raw());
        key
    });
    assert_eq!(store.next(), None);
    assert_eq!(store.try_ready(), Err(Full));
    assert_eq!(store.len(), Count::new(3));

    assert_eq!(store.remove(middle), Some(middle.index()));
    assert_eq!(store.next().map(links::Index::raw), Some(middle.index()));
    let safe = store.insert(9).expect("the same head");
    assert_eq!(safe.index(), middle.index());
    assert_eq!(store.next(), None);
}

#[test]
fn next_ends_with_identity() {
    let mut store = Store::<u32, (), 2>::try_new(Count::new(1)).expect("one slot");
    for round in 0..2 {
        let index = store.next().expect("identity left");
        let key = unsafe { Vacant::from_next(&mut store, index) }.insert(round);
        assert_eq!(store.remove(key), Some(round));
    }
    assert_eq!(store.next(), None);
    assert_eq!(store.try_ready(), Err(NoIdentity));
}

#[test]
fn reused_never_retires() {
    let value = Rc::new(7);
    let mut store = Reused::try_new(Count::new(2)).expect("two slots");
    for _ in 0..1000 {
        let index = fill(&mut store, &value);
        assert_eq!(Rc::strong_count(&value), 2);
        assert_eq!(*Position::from(proven(&store, index)).read(), value);
        *Occupied::from_live(proven(&mut store, index)).into_mut() = Rc::new(8);
        assert_eq!(Rc::strong_count(&value), 1);
        let gone = Occupied::from_live(proven(&mut store, index)).remove();
        assert_eq!(*gone, 8);
        assert_eq!(store.next(), Some(index));
    }
    assert_eq!(store.remaining(), Count::new(2));
    assert_eq!(store.try_ready(), Ok(()));

    let first = fill(&mut store, &value);
    let second = fill(&mut store, &value);
    assert_ne!(first, second);
    assert_eq!(store.next(), None);
    assert_eq!(store.try_ready(), Err(Full));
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

    let listed = Parked::from_live(proven(&mut store, index)).list();
    assert!(Rc::ptr_eq(listed.get(), &value));
    drop(listed);
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Occupied(_))
    ));

    Occupied::from_live(proven(&mut store, index))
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
    let [first, second, third] = [(); 3].map(|_| fill(&mut store, &value));
    assert_eq!(Rc::strong_count(&value), 4);

    for (index, mark) in [(first, 1), (second, 2)] {
        Occupied::from_live(proven(&mut store, index)).park(mark);
    }
    let gone = Parked::from_live(proven(&mut store, second)).remove();
    assert!(Rc::ptr_eq(&gone, &value));
    drop(gone);
    assert_eq!(Rc::strong_count(&value), 3);
    *Parked::from_live(proven(&mut store, first)).into_mut() = Rc::new(4);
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
    let later = Rc::new(7);
    let mut store = Store::<Rc<u32>, (), 1>::try_new(Count::new(2)).expect("two slots");
    assert!(store.lodged(0).is_none());
    assert!(store.lodged(2).is_none());

    let first = Vacant::try_reserve(&store).expect("first free slot");
    let index = first.index();
    assert!(store.lodged(index.raw()).is_none());
    let key = first.insert(value.clone());
    assert!(matches!(
        store.lodged(index.raw()),
        Some(Lodged::Occupied(found)) if Rc::ptr_eq(found, &value)
    ));

    let loan = store.value_at(index.raw()).expect("first published value");
    let mut last = Vacant::try_reserve(&store).expect("last free slot");
    let tail = last.index();
    assert!(store.lodged(tail.raw()).is_none());
    assert_eq!(Vacant::try_reserve(&store).err(), Some(Full));
    assert!(Rc::ptr_eq(loan, &value));

    last.uninit().write(later.clone());
    let last_key = Vacant::publish(unsafe { depot::raw::Proof::initialized(last) });
    assert_eq!(last_key.index(), tail.raw());
    assert!(Rc::ptr_eq(loan, &value));
    assert!(matches!(
        store.lodged(tail.raw()),
        Some(Lodged::Occupied(found)) if Rc::ptr_eq(found, &later)
    ));

    assert!(store.remove(key).is_some());
    assert_eq!(store.remaining(), Count::new(1));
    assert!(store.lodged(index.raw()).is_none());
    assert!(Lodged::at(&mut store, index.raw()).is_none());

    assert!(store.remove(last_key).is_some());
    assert_eq!(Vacant::try_reserve(&store).err(), Some(NoIdentity));
}

#[test]
fn exact_needs_listed_key() {
    let value = Rc::new(6);
    let mut store = Marked::try_new(Count::new(2)).expect("two slots");
    let index = store.next().expect("room");
    let key = unsafe { Vacant::from_next(&mut store, index) }.insert(value.clone());
    assert_eq!(key.exact(&store), Some(index));
    let mut wide = Marked::try_new(Count::new(3)).expect("three slots");
    while let Some(other) = wide.next() {
        let vacant = unsafe { Vacant::from_next(&mut wide, other) };
        let foreign = vacant.insert(value.clone());
        assert_eq!(foreign.exact(&store), (other == index).then_some(index));
    }
    assert_eq!(wide.len(), Count::new(3));

    drop(Occupied::from_live(proven(&mut store, index)).park(4));
    assert_eq!(key.exact(&store), None);
    drop(Parked::from_live(proven(&mut store, index)).list());
    assert_eq!(key.exact(&store), Some(index));

    drop(Occupied::from_live(proven(&mut store, index)).remove());
    assert_eq!(key.exact(&store), None);
    assert_eq!(fill(&mut store, &value), index);
    assert_eq!(key.exact(&store), None);
}
