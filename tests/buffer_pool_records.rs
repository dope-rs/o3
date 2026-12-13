use o3::buffer::{
    View,
    pool::owners::records::{Batch, Full, Plan},
    storage::text::tagged::{Scan, Step},
    write::consume,
};
use std::num::NonZero;

#[test]
fn retains_frozen_slots() {
    let two = NonZero::new(2).expect("slots");
    let cap = NonZero::new(8).expect("capacity");
    let plan = Plan::<u8>::try_new(two, two, cap).expect("layout");
    assert_eq!(plan.bytes(), 16);
    let pool = plan
        .try_allocate()
        .expect("slots")
        .try_pool()
        .expect("pool");
    let [first, second] = [b"Cx\0\0", b"Cy\0\0"].map(|bytes| {
        let scan = Scan::<_, b'C'>::new(View::new(bytes));
        let Step::End(end) = scan.try_next().expect("value") else {
            unreachable!("single")
        };
        end.try_bind::<1>().expect("fixed")
    });
    let scan = Scan::<_, b'C'>::new(View::new(b"Cz\0M0\0\0"));
    let Step::Field(_, _, scan) = scan.try_next().expect("extra") else {
        unreachable!("field")
    };
    let Step::End(end) = scan.try_next().expect("end") else {
        unreachable!("end")
    };
    let large = end.try_bind::<1>().expect("fixed");
    let mut a = pool.acquire().expect("slot a");
    let mut b = pool.acquire::<1, 1>().expect("slot b");
    b.set_first(0);
    a.try_append(0, &first).expect("one");
    let short = consume::Error::new(NonZero::new(7).expect("large"), 4);
    assert_eq!(a.try_append(1, &large), Err(Full::Bytes(short)));
    a.set_first(2);
    a.try_append(3, &second).expect("two");
    assert_eq!(a.try_append(4, &large), Err(Full::Records(two)));
    let frozen = a.freeze();
    assert!(pool.acquire::<1, 1>().is_none());
    assert!(b.freeze().is_none());
    let mut b = pool.acquire().expect("reused");
    b.try_append(4, &second).expect("fresh");
    drop(pool);
    {
        let mut records = Batch::iter(frozen.as_ref());
        assert_eq!(records.len(), 2);
        for expected in [(2, "x"), (3, "y")] {
            let (index, record) = records.next().expect("record");
            assert_eq!((index, record.split().expect("value").text().0), expected);
        }
    }
    drop(frozen);
    let other = b.freeze();
    let (index, record) = Batch::iter(other.as_ref()).next().expect("reused");
    assert_eq!((index, record.split().expect("value").text().0), (4, "y"));
    let empty = plan
        .try_allocate()
        .expect("slots")
        .try_pool()
        .expect("pool");
    drop(empty.acquire::<1, 1>());
}
