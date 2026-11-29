pub mod common;

use std::cell::Cell;

use common::{Counted, alloc::system::Tracker};
use o3::depot::{capacity::Count, heap::raw::Min};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn owns_two_orders_and_one_bounded_pass() {
    let (created, counts) = Tracker::measure(|| Min::<u64, String>::try_new(Count::new(3)));
    let mut queue = created.expect("three resident slots");
    assert_eq!(counts[0], 1);
    assert_eq!(queue.capacity(), 3);
    assert!(queue.sweep().is_empty());

    let input = [String::from("a"), String::from("b"), String::from("c")];
    let (output, counts) = Tracker::measure(|| {
        for (priority, value) in [30, 10, 20].into_iter().zip(input) {
            let mut entry = queue.vacant().expect("original free slot");
            entry.slot().get_mut().write(value);
            unsafe { entry.publish(priority) };
        }
        assert!(queue.vacant().is_none());
        assert_eq!(queue.min(), Some(&10));
        assert!(queue.remove_min(&9).is_none());
        {
            let mut pass = queue.sweep();
            assert_eq!(pass.len(), 3);
            for expected in ["a", "b", "c"] {
                let mut front = pass.next().expect("initial cardinality");
                assert_eq!(front.get_mut().as_str(), expected);
                front.rotate();
            }
            assert!(pass.next().is_none());
        }
        let b = queue
            .remove_min(&10)
            .expect("inclusive minimum")
            .into_inner();
        let a = {
            let mut pass = queue.sweep();
            assert_eq!(pass.len(), 2);
            let a = pass
                .next()
                .expect("first admitted head")
                .remove()
                .into_inner();
            let mut second = pass.next().expect("remaining admitted head");
            assert_eq!(second.get_mut().as_str(), "c");
            second.rotate();
            assert!(pass.next().is_none());
            a
        };
        let c = queue
            .sweep()
            .next()
            .expect("rotated survivor")
            .remove()
            .into_inner();
        assert_eq!(queue.len(), 0);
        assert!(queue.sweep().next().is_none());
        [a, b, c]
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(output, ["a", "b", "c"]);
}

#[test]
fn retirement_consumes_the_original_value_once() {
    let values = Cell::new(Some(0));
    let mut selected = std::ptr::null_mut();
    let mut queue = Min::try_new(Count::new(3)).expect("shared allocation");
    for (priority, value) in [(30, 3), (10, 1), (20, 2)] {
        let mut entry = queue.vacant().expect("admitted free slot");
        let mut slot = entry.slot();
        let value = slot.get_mut().write(common::Owner {
            value,
            drops: Counted(&values),
        });
        if priority == 10 {
            selected = value as *mut _;
        }
        drop(slot);
        unsafe { entry.publish(priority) };
    }
    let mut removed = queue.remove_min(&10).expect("known minimum");
    assert_eq!(removed.get_mut() as *mut _, selected);
    assert_eq!(removed.get_mut().value, 1);
    assert_eq!(values.get(), Some(0));
    drop(removed);
    assert_eq!(values.get(), Some(1));
    drop(queue);
    assert_eq!(values.get(), Some(3));
}
