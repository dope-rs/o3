use crate::common;

use std::{cell::Cell, num::NonZero, ops::ControlFlow};

use o3::{
    alloc,
    depot::{Bounds, index::bitmap},
};

#[test]
fn mapped_grants() {
    let mut build = bitmap::raw::Build::<u64, u16>::try_new(67, 2).expect("setup");
    let mut table = loop {
        match build.next() {
            ControlFlow::Break(table) => break table,
            ControlFlow::Continue(place) => {
                let value = place.position().get();
                build = place.insert(value);
            }
        }
    };
    assert!(table.vacant(0).expect("reserved id").is_none());
    assert!(matches!(
        table.vacant(67),
        Err(Bounds {
            index: 67,
            capacity: 67
        })
    ));
    {
        let vacancy = table.first().expect("lowest");
        assert_eq!(vacancy.id(), 1);
        assert_eq!(vacancy.place().expect("unused").position().get(), 2);
    }
    let grant = table
        .vacant(66)
        .expect("bounds")
        .expect("free")
        .place()
        .expect("room");
    let high = grant.position();
    assert_eq!(high.get(), 2);
    grant.insert(400);
    assert!(table.vacant(66).expect("bounds").is_none());
    let mut held = table.mapped(66).expect("mapped");
    assert_eq!(held.key(), Some(400));
    *held.get_mut() = 42;
    assert_eq!(held.parts(), (high, &mut 42));
    let first = table.first().expect("lowest");
    assert_eq!(first.id(), 1);
    first.place().expect("second").insert(500);
    assert!(table.first().expect("logical id").place().is_none());
    assert_eq!(table.key(66), Some(400));
    assert_eq!(table.at(high), Some((400, &42)));
    *table.at_mut(high).expect("row").1 = 43;
    table.mapped(66).expect("release").vacate();
    assert!(table.at(high).is_none());
    assert_eq!(table.key(66), None);
    let next = table.first().expect("next");
    assert_eq!(next.id(), 2);
    let grant = next.place().expect("reused");
    assert_eq!(grant.position(), high);
    grant.insert(600);
    assert_eq!(table.at(high), Some((600, &43)));
    assert!(table.at(NonZero::<u16>::MAX).is_none());
}

#[test]
fn partial_build() {
    let empty = bitmap::raw::Build::<(), ()>::try_new(0, 0).expect("empty");
    let mut table = empty.next().break_value().expect("complete");
    assert!(table.first().is_none());
    assert!(matches!(
        bitmap::raw::Build::<(), ()>::try_new(65537, 1),
        Err(alloc::Error::Overflow)
    ));
    assert!(matches!(
        bitmap::raw::Build::<(), ()>::try_new(1, 65536),
        Err(alloc::Error::Overflow)
    ));
    let drops = Cell::new(Some(0));
    let build = bitmap::raw::Build::<u64, _>::try_new(65536, 2).expect("large");
    let first = build.next().continue_value().expect("first");
    let build = first.insert((common::Counted(&drops), 1u128));
    let second = build.next().continue_value().expect("second");
    assert_eq!(drops.get(), Some(0));
    drop(second);
    assert_eq!(drops.get(), Some(1));
}
