use std::{num::NonZero, slice};

use o3::{
    base::num::bounded,
    buffer::{bytes::bounded::MAX, storage::provided::native},
    depot,
};

#[test]
fn keeps_issued() {
    let width = bounded::raw::NonZeroU32::<1, { MAX as u32 }>::exact::<4>();
    let entries = NonZero::new(2).expect("entries");
    let (mut pool, address) = native::raw::Pool::try_new(entries, width).expect("slots");
    pool.take().expect("abort").output().into_inner()[0] = 3;
    let mut first = pool.take().expect("retry");
    let start = first.output().into_inner().as_ptr();
    let id = first.issue();
    assert_eq!(id, 0);
    let base = native::raw::Context::buffer_ptr(&address, id, pool.capacity());
    assert_eq!(base.cast_const(), start);
    let bytes = unsafe { slice::from_raw_parts(base, 4) };
    let mut second = pool.take().expect("second");
    second.output().into_inner().fill(9);
    assert_eq!(second.issue(), 1);
    assert!(!pool.has_free());
    assert!(pool.take().is_none());
    assert_eq!(bytes, &[3, 0, 0, 0]);
    native::raw::Pool::recycle(unsafe { depot::raw::Proof::vacant(&mut pool, id) });
    let mut returned = pool.take().expect("returned");
    assert_eq!(returned.output().into_inner().as_ptr(), start);
    assert_eq!(returned.issue(), id);
}
