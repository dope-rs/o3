pub mod common;

use std::{mem::MaybeUninit, num::NonZero};

use common::buffer::domain::Capacity;
use o3::{
    base::{Zero, num::bounded::raw::NonZeroU32},
    buffer::{
        bytes::bounded::Value,
        raw::{Output, SizeError},
        resident,
        storage::{Owned, inline::Bytes},
        write,
    },
    depot::array,
    mem::Rejected,
};

#[test]
fn retains_destination() {
    let mut spare = [MaybeUninit::<u8>::uninit(); 3];
    let pointer = spare.as_mut_ptr().cast::<u8>();
    let output = Value::<&mut write::Output>::try_from(spare.as_mut_slice())
        .expect("bounded spare")
        .into_inner();
    assert_eq!((output.as_mut_ptr(), output.len()), (pointer, 3));

    let bytes = Bytes::<4>::from_slice(b"ab").expect("two byte prefix");
    let mut rows = array::Vec::<_, 1>::from_one(bytes).into_iter();
    let mut read = Output::try_new(rows.remove_front().expect("inline lease"))
        .map_err(Rejected::discard)
        .expect("positive capacity");
    read.try_append().expect("room for append");
    read.truncate();
    let suffix = read.suffix().into_inner();
    assert_eq!(suffix.len(), 2);
    unsafe { suffix.as_mut_ptr().write_bytes(b'c', 2) };
    assert_eq!(read.initialized().as_slice(), b"ab");
    unsafe { read.complete(NonZero::new(2).expect("positive completion")) };
    assert_eq!(read.initialized().as_slice(), b"abcc");
    assert_eq!(read.try_append(), Err(Zero));
    read.truncate();
    assert_eq!(read.initialized().as_slice(), b"ab");
    read.reset();
    assert_eq!(read.suffix().into_inner().len(), 4);
    drop(read.into_lease());
    assert!(rows.next().expect("returned inline lease").is_empty());

    Capacity(7).scope(|budget| {
        let empty = Owned::<resident::Budget<'_>>::default();
        let mut rows = array::Vec::<_, 1>::from_one(empty).into_iter();
        let (lease, error) = Output::try_new(rows.remove_front().expect("empty lease"))
            .err()
            .expect("zero capacity")
            .into_parts();
        assert_eq!(error, SizeError::Empty);
        let (sink, _) = lease.into_parts();
        let mut read = Output::try_allocate(sink, budget.any(), NonZeroU32::exact::<3>())
            .expect("charged lease");
        assert_eq!(read.suffix().into_inner().len(), 3);
        drop(read);
        assert_eq!(budget.resident(), 3);
        assert_eq!(rows.next().expect("returned charged lease").capacity(), 3);
        assert_eq!(budget.resident(), 0);
    });
}
