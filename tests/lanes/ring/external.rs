use std::{hint::black_box, marker::PhantomData, mem::MaybeUninit};

use crate::common::depot::queue::ring::{Owner, Record, Records, Tagged};
use o3::mem::slot;

#[test]
fn reserves_across_wrap() {
    let mut values = [0; 4];
    let mut plane = Owner::bind(&mut values, black_box(u32::MAX - 2));
    {
        let mut spare = Owner::edit(&mut plane);
        *spare.get_mut() = 7;
    }
    assert_eq!(plane.position, u32::MAX - 2);
    let mut first = Owner::edit(&mut plane);
    *first.get_mut() += 1;
    first.advance();
    Owner::push(&mut plane, &[Tagged(9, PhantomData)]);
    Owner::push(
        &mut plane,
        &[Tagged(10, PhantomData), Tagged(11, PhantomData)],
    );
    assert_eq!(plane.position, 1);
    assert_eq!(values, [11, 8, 9, 10]);
}

#[test]
fn peeks_until_advance() {
    let mut values = [4, 5, 6, 7];
    let mut plane = Owner::bind(&mut values, black_box(u32::MAX));
    {
        let head = Owner::front(&mut plane);
        assert_eq!(head.read().0, 7);
        assert_eq!(head.read().0, 7);
    }
    assert_eq!(plane.position, u32::MAX);
    let plane = Owner::front(&mut plane).advance();
    assert_eq!(plane.position, 0);
    assert_eq!(Owner::front(plane).read().0, 4);
}

#[test]
fn preserves_partial_fields() {
    let mut records = Records([MaybeUninit::new(Record(1, 2, 3, 4)); 2]);
    for spare in [false, true] {
        let (left, rest) = slot::raw::Field::new(&mut records, spare).split::<8>();
        let (middle, right) = rest.split::<12>();
        middle.write(5_u32);
        if !spare {
            left.write(6_u64);
            right.write(7_u16);
        }
    }
    let initial = unsafe { records.0.map(|slot| slot.assume_init()) };
    assert_eq!(initial, [Record(6, 5, 7, 4), Record(1, 5, 3, 4)]);
    for second in [true, false] {
        let (left, rest) = slot::raw::Field::new(&mut records, black_box(second)).split::<8>();
        left.write(8_u64);
        rest.split::<12>().1.write(9_u16);
    }
    assert_eq!(
        unsafe { records.0.map(|slot| slot.assume_init()) },
        [Record(8, 5, 9, 4); 2]
    );
}
