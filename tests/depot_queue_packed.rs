pub mod common;

use std::{cell::Cell, num::NonZero};

use common::Order;
use o3::depot::{
    capacity::{Count, Reason},
    queue::ring,
};

#[test]
fn packs_wrap() {
    let order = Cell::new(Some(0));
    let floor = NonZero::new(4).expect("batch");
    let mut window = ring::raw::Window::<Order<'_>>::new(Count::new(7));
    for value in 1..=9 {
        if value == 5 {
            let mut scan = window.scan::<false>();
            drop(scan.entry().expect("first").detach());
            scan.entry().expect("second").keep();
            drop(scan.entry().expect("third").detach());
            assert_eq!(scan.finish(), 2);
        }
        if value == 7 {
            drop(window.try_grow(floor).expect("spare"));
            let (first, second) = window.as_slices();
            assert_eq!((first.len(), second.len()), (3, 1));
            assert!(first.iter().chain(second).map(|v| v.1).eq([2, 4, 5, 6]));
            let tail = window.try_grow(floor).expect("grow").commit();
            drop(tail.insert(Order(&order, 0)));
            assert_eq!((window.len(), window.capacity()), (4, 7));
            assert!(window.as_slices().1.is_empty());
        }
        let tail = window.try_grow(floor).expect("tail").commit();
        if value < 7 {
            tail.insert(Order(&order, value)).publish();
        } else {
            let mut slot = tail.insert(Order(&order, 0));
            slot.get_mut().1 = value;
            slot.publish();
        }
    }
    assert!(matches!(window.try_grow(floor), Err(Reason::Full)));
    for keep in [0, 2] {
        let mut scan = window.scan::<true>();
        scan.entry().expect("last").keep();
        drop(scan.entry().expect("preceding").detach());
        for _ in 0..keep {
            scan.entry().expect("remaining").keep();
        }
        assert_eq!(scan.finish(), 1);
    }
    {
        let mut scan = window.scan::<false>();
        scan.entry().expect("second").keep();
        drop(scan.entry().expect("fourth").detach());
        scan.entry().expect("fifth").get_mut().1 = 3;
    }
    assert_eq!(window.edge::<false>().expect("front").1, 2);
    assert_eq!(window.edge::<true>().expect("back").1, 9);
    let (first, second) = window.as_slices();
    assert!(first.iter().chain(second).map(|v| v.1).eq([2, 3, 6, 9]));
    drop(window);
    assert_eq!(order.get(), Some(1_308_742_369));
}
