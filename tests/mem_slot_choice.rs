pub mod common;

use std::{cell::Cell, mem::MaybeUninit, ptr};

use common::{Order, alloc::owner::AlignedOrder};
use o3::mem::slot::{Fork, Vacant};

#[test]
fn selects_alternative() {
    let drops = Cell::new(Some(0));
    let mut slot = MaybeUninit::<Fork<Order<'_>, Fork<AlignedOrder<'_>, Order<'_>>>>::uninit();
    let base = ptr::from_ref(&slot).cast::<()>();
    let mut vacant = Vacant::new(&mut slot).after::<(), Order<'_>>();
    assert_eq!(vacant.as_mut_ptr().cast_const().cast(), base);
    let second = Vacant::new(&mut slot)
        .after::<(), AlignedOrder<'_>>()
        .insert(AlignedOrder(Order(&drops, 1)));
    assert_eq!(ptr::from_ref(&*second).cast(), base);
    let taken = second.into_inner();
    for (ordinal, release, expected) in [(2, Some(taken), 21), (3, None, 213)] {
        let place = Vacant::new(&mut slot).after::<(), _>();
        let item = place.insert(Order(&drops, ordinal));
        assert_eq!(ptr::from_ref(&*item).cast(), base);
        drop(item);
        if release.is_some() {
            assert_eq!(drops.get(), Some(2));
        }
        drop(release);
        assert_eq!(drops.get(), Some(expected));
    }
}
