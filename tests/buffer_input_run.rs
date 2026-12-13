use std::num::NonZero;

pub mod common;

use common::buffer::domain::Capacity;
use o3::buffer::{
    hold::{self, limits::Bound},
    raw::Input,
    resident,
    storage::Shared,
    write::consume::{Replay, Run},
};

#[test]
fn admits_run() {
    let mut bytes = *b"\x02\x08D\0\0\0\x05\x09D\0\0\0\x04D\0";
    let origin = bytes.as_ptr();
    let first = Input::from(&mut bytes)
        .try_prefix::<14>(1, NonZero::new(2).expect("first"))
        .expect("admission");
    let (run, count) = first.extend_be32(b'D', 6);
    assert_eq!(count.get(), 3);
    assert_eq!(run.view().as_slice().as_ptr(), origin);
    assert_eq!(run.view().as_slice(), b"\x02\x08D\0\0\0\x05\x09D\0\0\0\x04");
    assert_eq!(run.left(), 2);
}

#[test]
fn replays_slices() {
    let six = NonZero::new(6).expect("first");
    for suffix in [
        b"Z\0\0\0\x04".as_slice(),
        b"D\0\0\0\x03",
        b"D\0\0\0\x06zz",
        b"D\0\0\0\x05",
    ] {
        let mut source = [b"D\0\0\0\x05a".as_slice(), suffix].concat();
        let first = Input::from(&mut source)
            .try_prefix::<32>(5, six)
            .expect("prefix");
        let (run, count) = first.extend_be32(b'D', 6);
        assert_eq!(count.get(), 1);
        assert_eq!(run.left(), suffix.len());
        assert_eq!(run.into_inner().view().as_slice(), b"D\0\0\0\x05a");
    }

    Capacity(11).scope(|budget| {
        let budget = budget.any();
        let mut source = Shared::try_copy(b"D\0\0\0\x05aD\0\0\0\x04D\0\0\0\x05z").expect("source");
        let origin = source.as_ref().as_ptr();
        let first = Input::from(&mut source)
            .try_prefix::<16>(5, six)
            .expect("prefix");
        let (run, count) = first.extend_be32(b'D', 6);
        assert_eq!((count.get(), run.left()), (2, 6));
        let replay = run.replay();
        assert!(
            replay
                .try_share(budget, Bound::new(0))
                .expect("decline")
                .is_none()
        );
        let retained = replay.try_retain(budget).expect("retain");
        let copy = replay.try_copy(budget).expect("copy");
        assert_eq!(budget.resident(), 11);
        assert!(matches!(
            replay.try_copy(budget),
            Err(hold::Error::Resident(resident::AllocError::Budget(_)))
        ));
        drop(source);
        assert_eq!(retained.as_ref().as_ptr(), origin.wrapping_add(5));
        assert_ne!(copy.as_ref().as_ptr(), retained.as_ref().as_ptr());
        for stored in [retained, copy] {
            assert!(
                stored
                    .slices()
                    .map(|part| part.into_prefix().as_slice())
                    .eq([b"a".as_slice(), b""])
            );
        }
        assert_eq!(budget.resident(), 0);

        let mut single = b"\x01D\0\0\0\x04".as_slice();
        let input = Input::from(&mut single)
            .try_prefix::<6>(0, six)
            .expect("body");
        let body = Replay::single(&input).try_copy(budget).expect("single");
        assert_eq!(body.slices().count(), 1);
        assert_eq!(body.into_shared().as_ref(), single);
    });
}
