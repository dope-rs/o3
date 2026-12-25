use o3::store::vector;
use std::rc;

/// a place holds one guest after the other, and each leaves it once
#[test]
fn places() {
    for path in 0..5u32.pow(5) {
        let item = rc::Rc::new(());
        let mut place = None;
        for turn in 0..5 {
            use o3::store::slot::Entry;
            let is_held = match (Entry::at(&mut place), path / 5u32.pow(turn) % 5) {
                (Entry::Vacant(room), 0) => {
                    rc::Rc::ptr_eq(room.insert(item.clone()).get_mut(), &item)
                }
                (Entry::Vacant(_), _) => false,
                (Entry::Occupied(seat), 0) => rc::Rc::ptr_eq(seat.into_mut(), &item),
                (Entry::Occupied(seat), 1) => {
                    rc::Rc::ptr_eq(seat.clear().insert(item.clone()).into_mut(), &item)
                }
                (Entry::Occupied(seat), 2) => {
                    let gone = seat.take();
                    rc::Rc::ptr_eq(gone.place.insert(gone.value).into_mut(), &item)
                }
                (Entry::Occupied(seat), 3) => !rc::Rc::ptr_eq(&seat.take().value, &item),
                (Entry::Occupied(seat), _) => {
                    seat.clear();
                    false
                }
            };
            let count = 1 + usize::from(is_held);
            assert_eq!(
                (place.is_some(), rc::Rc::strong_count(&item)),
                (is_held, count)
            );
        }
    }
}

/// a box of two parts on a line of its own: one guest follows the other, and what stays does not move
#[test]
fn lodge() {
    use o3::store::slot::Lodge;
    use std::mem::MaybeUninit;
    type Held<G> = Lodge<G, [u8; 48]>;
    assert_eq!(
        [size_of::<Held<(u64, u8)>>(), align_of::<Held<u8>>()],
        [64; 2]
    );
    assert_eq!(size_of::<Held<MaybeUninit<(u64, u8)>>>(), 64);
    let (stays, guest) = (rc::Rc::new(()), rc::Rc::new(()));
    let mut empty = Lodge::new([Some(stays.clone()), None]);
    let place = &raw const empty.keep;
    for turn in 0..3 {
        let mut full = empty.write((turn, guest.clone()));
        full.keep.swap(0, 1);
        let ((number, one), next) = full.take();
        assert_eq!((number, rc::Rc::strong_count(&one)), (turn, 2));
        empty = next;
    }
    assert!(&raw const empty.keep == place && rc::Rc::strong_count(&guest) == 1);
    drop(empty.write((3, guest.clone())));
    assert_eq!(
        [rc::Rc::strong_count(&stays), rc::Rc::strong_count(&guest)],
        [1; 2]
    );
}

/// every order of ten steps, items are dropped once wherever they lie then
#[test]
fn inline() {
    for path in 0..1u32 << 10 {
        use o3::store::vector::Dropped;
        let item = rc::Rc::new(());
        let mut row = vector::Borne::<rc::Rc<()>, u8, 3, Dropped>::blank();
        let mut count = 0;
        for turn in 0..10 {
            if path >> turn & 1 == 0 {
                let room = row.vacant().map(|room| room.insert(item.clone()).get());
                assert_eq!(room.ok(), (count < 3).then_some(count + 1));
                count = 3.min(count + 1);
            } else {
                use o3::store::vector::Occupied;
                let last = row.last().map(Occupied::take);
                assert_eq!(last.is_ok(), count > 0);
                count = count.saturating_sub(1);
            }
            let size = usize::from(count);
            assert_eq!(
                (row.as_ref().len(), rc::Rc::strong_count(&item)),
                (size, size + 1)
            );
        }
        match row.whole() {
            Ok(all) => assert!(count == 3 && all.iter().all(|one| rc::Rc::strong_count(one) == 4)),
            Err(row) => assert!(count < 3 && row.count() == count && row.as_ref().len() < 3),
        }
        assert_eq!(rc::Rc::strong_count(&item), 1);
    }
}

/// a row of plain items is copied whole, and only what it holds is compared
#[test]
fn copied() {
    use o3::{
        proof::{outcome::Crowded, range::Slice},
        store::vector::Copied,
    };
    type Row = vector::Borne<u8, u16, 3, Copied>;
    let row = |text| Row::from(Slice::prefix(text));
    let mut one = row(b"abcd");
    let two = one;
    assert!(one.last().is_ok_and(|last| last.take() == b'c'));
    assert!(one != two && one == row(b"ab") && two.as_ref() == b"abc");
    assert!(one.vacant().is_ok_and(|room| room.insert(b'c') == 3) && one == two);
    assert!(matches!(one.vacant(), Err(Crowded { cap }) if cap == 3));
}

#[test]
fn zero() {
    use o3::store::zero::Zeroed;
    use std::cell::Cell;
    let zeros = <[Cell<[u32; 2]>; 2]>::ZERO;
    assert_eq!(zeros.map(Cell::into_inner), [[0; 2]; 2]);
}
