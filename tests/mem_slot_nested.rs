pub mod common;

use std::{cell::Cell, mem::MaybeUninit, ptr};

use common::{
    Order,
    alloc::owner::{Aligned, AlignedOrder, CALLS, ZstOrder},
};
use o3::{
    base::Either,
    mem::slot::{Product, Vacant},
};

type Event<'a> = Product<u8, (), (), Result<AlignedOrder<'a>, u16>>;

#[test]
fn projects_result() {
    let drops = Cell::new(Some(0));
    let mut event = MaybeUninit::<Event<'_>>::uninit();
    let address = event.as_ptr().addr() + align_of::<Event<'_>>();
    for input in [Ok(AlignedOrder(Order(&drops, 1))), Err(73_u16)] {
        let result = Vacant::new(&mut event).after::<u8, _>().insert(input);
        assert_eq!(ptr::from_ref(&*result).addr(), address);
        let expected = result.as_ref().ok().map(ptr::from_ref);
        let value = result.into_result();
        match expected {
            Some(payload) => assert!(ptr::eq(&*value.expect("success"), payload)),
            None => assert!(matches!(value, Err(73))),
        }
    }
    let mut tag = MaybeUninit::<u8>::uninit();
    let end = tag.as_ptr().wrapping_add(1);
    let empty = Vacant::new(&mut tag).after::<u8, ()>().insert(());
    assert!(ptr::eq(&*empty, end.cast()));
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn projects_either() {
    let drops = Cell::new(Some(0));
    let mut event = MaybeUninit::<Either<Order<'_>, AlignedOrder<'_>>>::uninit();
    let header = Vacant::new(&mut event).insert(Either::Left(Order(&drops, 1)));
    let Either::Left(header) = header.into_either() else {
        unreachable!("header")
    };
    drop(header.into_inner());
    let body = Vacant::new(&mut event).insert(Either::Right(AlignedOrder(Order(&drops, 2))));
    let Either::Right(value) = &*body else {
        unreachable!("body")
    };
    let address = ptr::from_ref(value);
    let Either::Right(payload) = body.into_either() else {
        unreachable!("body")
    };
    assert!(ptr::eq(&*payload, address));
    drop(payload);
    assert_eq!(drops.get(), Some(12));
}

#[test]
fn withdraws_child() {
    let drops = Cell::new(Some(0));
    let mut event = MaybeUninit::<Event<'_>>::uninit();
    let root = event.as_ptr();
    let child = Vacant::new(&mut event).insert_after::<u8, _>(AlignedOrder(Order(&drops, 1)));
    let address = ptr::from_ref(child.get());
    assert_eq!(address.addr(), root.addr() + align_of::<Event<'_>>());
    let slot = child.into_slot();
    assert!(ptr::eq(&*slot, address));
    drop(slot);
    let child = Vacant::new(&mut event).insert_after::<u8, _>(Order(&drops, 2));
    let (value, vacant) = child.take();
    drop(value);
    let whole = vacant.insert(Event {
        tag: 1,
        prefix: (),
        head: (),
        body: Ok(AlignedOrder(Order(&drops, 3))),
    });
    assert!(ptr::eq(&*whole, root));
    drop(whole);
    assert_eq!(drops.get(), Some(123));

    let mut cell = MaybeUninit::<Aligned>::uninit();
    let end = cell.as_ptr().wrapping_add(1);
    let count = CALLS.get();
    let child = Vacant::new(&mut cell).insert_after::<u8, _>(ZstOrder);
    assert!(ptr::eq(child.get(), end.cast()));
    drop(child);
    assert_eq!(CALLS.get(), count + 1);
}
