pub mod common;

use common::buffer::scatter::Scatter;
use o3::buffer::{
    pool,
    write::{
        Init as _,
        measured::{Fields, Fixed, Group, Overflow, Plan, Source as _},
    },
};

#[test]
fn publishes_measured() {
    let rows = [b"".as_slice(), b"1234567890"];
    let pairs = [(b"a".as_slice(), b"xyz".as_slice())];
    let source = Group((
        Fixed::<Scatter>::VALUE,
        (
            Fields::<Scatter, _>::new(rows.as_slice()),
            Fields::<Scatter, _>::new(pairs.as_slice()),
        ),
    ));
    let plan = Plan::try_new((source, (None::<&[u8]>, Some(b"!")))).expect("size");
    let expected = b"DATA#0\r\n\r\n#10\r\n1234567890\r\n#1\r\na\r\n#3\r\nxyz\r\n!";
    let small = pool::Pool::try_new(1, expected.len() - 1).expect("short pool");
    let (plan, error) = plan.try_bind(&small).err().expect("one short");
    let (need, room) = error.into_parts();
    assert_eq!((need.get(), room), (expected.len(), expected.len() - 1));
    let pool = pool::Pool::try_new(1, expected.len()).expect("pool");
    let bound = plan.try_bind(&pool).ok().expect("capacity");
    drop(pool.acquire().expect("deferred"));
    let frame = bound.acquire().expect("free slot");
    assert_eq!(frame.as_ref(), expected);

    let mut target = small.acquire().expect("unused");
    target.try_init(b"p").expect("prefix");
    let field = Fields::<Scatter, _>::new((b"2".as_slice(), b"OK".as_slice()));
    assert_eq!(
        field.try_add(usize::MAX - 6),
        Err(Overflow {
            left: usize::MAX,
            right: 2
        })
    );
    target
        .try_init(Plan::try_new(field).expect("size"))
        .expect("suffix");
    assert_eq!(target.as_ref(), b"p#2\r\nOK\r\n");
}
