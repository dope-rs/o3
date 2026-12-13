pub mod common;

use common::Order;
use o3::mem::{raw::Storage, slot::Loan};
use std::{cell::Cell, ptr};

#[test]
fn rejoins_occupied_root() {
    let drops = Cell::new(Some(0));
    let mut owner = (7_u8, Storage::new(()));
    let original = ptr::from_ref(&owner);
    let root = Loan::select(&mut owner, |pair| &mut pair.1)
        .err()
        .expect("vacant");
    assert_eq!(ptr::from_ref(&*root), original);
    root.1.insert(Order(&drops, 1));
    {
        let mut loan = Loan::select(root, |pair| &mut pair.1).expect("occupied");
        loan.get_mut().1 = 2;
    }
    let loan = Loan::select(root, |pair| &mut pair.1).expect("retry");
    assert_eq!(loan.get().1, 2);
    let (value, root) = loan.take();
    assert_eq!(ptr::from_ref(&*root), original);
    assert!(root.1.get().is_none());
    root.1.insert(Order(&drops, 3));
    let root = Loan::select(root, |pair| &mut pair.1)
        .expect("reused")
        .clear();
    assert_eq!(ptr::from_ref(&*root), original);
    assert!(root.1.get().is_none());
    assert_eq!(drops.get(), Some(3));
    drop(value);
    assert_eq!(drops.get(), Some(32));
}
