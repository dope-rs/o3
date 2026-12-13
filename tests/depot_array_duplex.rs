pub mod common;

use common::alloc::owner::Aligned;
use o3::{
    base::num::bounded::raw::NonZeroU32,
    depot::{Bounds, array::raw::Duplex},
};
use std::{mem, num::NonZero, ptr};

#[test]
fn paired_windows() {
    let count = NonZero::new(2).expect("two");
    let pool = Duplex::<u8, Aligned>::try_new(count, NonZeroU32::exact::<3>()).expect("pool");
    assert!(matches!(
        pool.try_take(2),
        Err(Bounds {
            index: 2,
            capacity: 2
        })
    ));
    let (mut a, mut b) = pool.try_take(0).expect("index").expect("first");
    let (mut c, mut d) = pool.try_take(1).expect("index").expect("second");
    a.entry(2).err().expect("vacant").insert(1);
    b.entry(2).err().expect("vacant").insert(Aligned(2));
    c.entry(2).err().expect("vacant").insert(3);
    d.entry(2).err().expect("vacant").insert(Aligned(4));
    for (half, value) in [(&b, 2), (&d, 4)] {
        let item = half.get(2).expect("occupied");
        assert!(ptr::from_ref(item).is_aligned());
        assert_eq!(item.0, value);
    }
    assert_eq!((a.pop(), c.pop()), (Some(1), Some(3)));
    let hold = b.into_claim();
    drop(a);
    assert!(pool.try_take(0).expect("index").is_none());
    drop(hold);
    let (left, right) = pool.try_take(0).expect("index").expect("released");
    assert!(left.is_empty() && right.is_empty());
    mem::forget(c.into_claim());
    drop(d);
    assert!(pool.try_take(1).expect("index").is_none());
}
