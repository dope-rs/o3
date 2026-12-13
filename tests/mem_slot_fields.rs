pub mod common;

use std::{cell::Cell, mem::MaybeUninit, ptr};

use common::{
    Order,
    alloc::owner::{AlignedOrder, CALLS, ZstOrder},
};
use o3::mem::slot::{Product, Vacant};

#[test]
fn retire_product() {
    let order = Cell::new(Some(0));
    let mut place = MaybeUninit::uninit();
    let owner = Vacant::new(&mut place).insert(Product {
        tag: 1u8,
        prefix: 2u32,
        head: AlignedOrder(Order(&order, 1)),
        body: AlignedOrder(Order(&order, 2)),
    });
    let fields = (ptr::from_ref(&owner.head), ptr::from_ref(&owner.body));
    let field = ptr::from_ref(&owner.tag);
    let (mut tag, head, body) = owner.split();
    assert_eq!(fields, (ptr::from_ref(&*head), ptr::from_ref(&*body)));
    *tag.get_mut() = 0;
    drop(body);
    assert_eq!(order.get(), Some(2));
    drop(head);
    assert_eq!(order.get(), Some(21));
    assert_eq!(ptr::from_ref(&*tag), field);
    assert_eq!(*tag, 0);

    CALLS.set(0);
    let mut place = MaybeUninit::uninit();
    let owner = Vacant::new(&mut place).insert(Product {
        tag: (),
        prefix: (),
        head: ZstOrder,
        body: ZstOrder,
    });
    let (_, head, body) = owner.split();
    assert!(ptr::eq(&*head, &*body));
    drop(body);
    assert_eq!(CALLS.get(), 1);
    drop(head);
    assert_eq!(CALLS.get(), 2);
}
