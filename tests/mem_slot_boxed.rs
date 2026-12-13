pub mod common;

use std::{cell::Cell, marker::PhantomPinned, ptr};

use common::{Order, alloc::owner::AlignedOrder};
use o3::mem::slot::Boxed;

#[test]
fn boxed_refusal() {
    let drops = Cell::new(Some(0));
    let result = Boxed::<(), _, _, _, _, ()>::try_new(|a, b, c, d, _| {
        let _a = a.insert((Order(&drops, 1), PhantomPinned));
        let _b = b.insert(Order(&drops, 2));
        let _c = c.insert(Order(&drops, 3));
        let _d = d.insert(Order(&drops, 4));
        Err(5)
    });
    assert!(matches!(result, Err(5)));
    assert_eq!(drops.get(), Some(4321));
}

#[test]
fn boxed_pins() {
    let drops = Cell::new(Some(0));
    let mut owner = Boxed::try_new(|a, b, c, d, e| {
        let a = a.insert((Order(&drops, 1), PhantomPinned));
        let b = b.insert(Order(&drops, 2));
        let c = c.insert(Order(&drops, 3));
        let d = d.insert(Order(&drops, 4));
        let e = e.insert(AlignedOrder(Order(&drops, 5)));
        let fields = [&a.0, &*b, &*c, &*d, &e.0].map(ptr::from_ref);
        Ok::<_, ()>(((fields, Order(&drops, 0)), a, b, c, d, e))
    })
    .expect("product");
    let ((fields, meta), a, b, c, d, e) = owner.as_mut().project();
    meta.1 = 6;
    assert_eq!(*fields, [&a.0, &*b, &*c, &*d, &e.0].map(ptr::from_ref));
    drop(owner);
    assert_eq!(drops.get(), Some(612345));
}
