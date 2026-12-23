use o3::{
    proof::{Primal as _, range},
    store::vector,
};
use std::rc;

#[test]
fn inline() {
    use o3::proof::outcome::Dry;
    let mut data = vector::Borne::<u8, u8, 3, vector::Bitwise>::BLANK;
    assert!(matches!(data.last(), Err(Dry)));
    assert!(data.vacant().is_ok());
    for n in 1..=3 {
        assert_eq!(data.vacant().expect("room").insert(n), n);
    }
    let saved = data;
    assert_eq!(data.vacant().err().expect("full").cap, 3);
    assert_eq!(data.last().expect("last").take(), 3);
    assert_eq!(
        (data.as_ref(), saved.as_ref()),
        (&[1, 2][..], &[1, 2, 3][..])
    );
    assert!(data != saved);
    data.vacant().expect("room").insert(4);
    assert_eq!(data.as_ref(), [1, 2, 4]);
}

#[test]
fn slices() {
    use o3::proof::range::Slice;

    let label = vector::Borne::<u8, u16, 5, vector::Bitwise>::from(Slice::prefix(b"abcdefg"));
    assert_eq!((label.as_ref(), label.count().get()), (&b"abcde"[..], 5));
    let empty = vector::Borne::<u8, u8, 5, vector::Bitwise>::from(Slice::prefix(b""));
    assert!(empty.as_ref().is_empty());
}

#[test]
fn owned() {
    let item = rc::Rc::new(());
    let mut row = vector::Borne::<rc::Rc<()>, u32, 3, vector::Winding>::BLANK;
    for held in 2..5 {
        row.vacant().expect("room").insert(item.clone());
        assert_eq!(rc::Rc::strong_count(&item), held);
    }
    assert!(row.last().is_ok());
    assert_eq!(rc::Rc::strong_count(&item), 4);
    drop(row.last().expect("last").take());
    assert_eq!((row.count().get(), rc::Rc::strong_count(&item)), (2, 3));
    drop(row);
    assert_eq!(rc::Rc::strong_count(&item), 1);
}

#[test]
fn ways() {
    for path in 0..1u32 << 10 {
        let item = rc::Rc::new(());
        let mut row = vector::Borne::<rc::Rc<()>, u8, 3, vector::Winding>::blank();
        let mut held = 0;
        for turn in 0..10 {
            if path >> turn & 1 == 0 {
                let room = row.vacant();
                assert_eq!(room.is_ok(), held < 3);
                held += usize::from(room.map(|room| room.insert(item.clone())).is_ok());
            } else {
                use o3::store::vector::Top;
                let last = row.last();
                assert_eq!(last.is_ok(), held > 0);
                held -= usize::from(last.map(Top::take).is_ok());
            }
            assert_eq!(
                (row.as_ref().len(), rc::Rc::strong_count(&item)),
                (held, held + 1)
            );
        }
        match row.whole() {
            Ok(all) => assert_eq!((all.len(), rc::Rc::strong_count(&item)), (held, 4)),
            Err(row) => {
                assert!(held < 3 && row.as_ref().len() == held);
                assert_eq!(rc::Rc::strong_count(&item), held + 1);
            }
        }
        assert_eq!(rc::Rc::strong_count(&item), 1);
    }
}

#[test]
fn whole() {
    let mut row = vector::Borne::<String, u8, 3, vector::Winding>::BLANK;
    let mut count = 0;
    let all = loop {
        while let Ok(room) = row.vacant() {
            room.insert(count.to_string());
            count += 1;
        }
        row = match row.whole() {
            Ok(all) => break all,
            Err(row) => row,
        };
    };
    assert_eq!(all, ["0", "1", "2"]);
    let none = vector::Borne::<String, u8, 0, vector::Winding>::BLANK;
    assert!(matches!(none.whole(), Ok([])));
}

#[test]
fn pile() {
    use o3::proof::range::Degree;
    let two = range::Fitted::<u32, Degree<9>>::fixed::<2>();
    let mut rows = vector::Pile::<u64>::reserve(two).expect("memory");
    assert_eq!((rows.len(), rows.capacity()), (0, 2));
    rows.push(1);
    let nine = range::Fitted::<u32, Degree<9>>::fixed::<9>();
    assert_eq!(vector::Pile::copy(&rows).expect("memory"), [1]);
    assert_eq!(vector::Pile::paired(&rows).expect("memory").capacity(), 1);
    assert_eq!(vector::Pile::text("한").expect("memory"), "한");
    assert_eq!(vector::Pile::string(nine).expect("memory").capacity(), 9);
}

#[test]
fn bounds() {
    use o3::proof::{outcome::Dearth, range::Reach};

    type Count<T> = range::Fitted<usize, Reach<T>>;
    let spare = isize::MAX as usize / size_of::<[u64; 3]>();
    assert!(Count::<[u64; 3]>::try_from(spare).is_ok());
    assert_eq!(
        Count::<[u64; 3]>::try_from(spare + 1).err(),
        Some(Dearth {
            need: spare + 1,
            spare
        })
    );
    let most = Count::<()>::try_from(usize::MAX).expect("no bytes");
    assert!(vector::Pile::<()>::reserve(most).is_ok());
}
