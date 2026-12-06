pub mod common;

use std::{cell::Cell, ptr};

use common::{Counted, alloc::system::Tracker};
use o3::depot::{capacity::Count, heap::raw::Min};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn keeps_two_orders() {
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
        assert_eq!(*queue.minimum().expect("borrowed minimum").priority(), 10);
        assert!(queue.remove_min(&9).is_none());
        {
            let mut pass = queue.sweep();
            assert_eq!(pass.len(), 3);
            for (priority, expected) in [(30, "a"), (10, "b"), (20, "c")] {
                let mut front = pass.next_entry().expect("initial cardinality");
                assert_eq!(*front.priority(), priority);
                assert_eq!(front.get_mut().as_str(), expected);
                front.rotate();
            }
            assert!(pass.next_entry().is_none());
        }
        let b = queue
            .remove_min(&10)
            .expect("inclusive minimum")
            .into_inner();
        let a = {
            let mut pass = queue.sweep();
            assert_eq!(pass.len(), 2);
            let a = pass
                .next_entry()
                .expect("first admitted head")
                .remove()
                .into_inner();
            let mut second = pass.next_entry().expect("remaining admitted head");
            assert_eq!(second.get_mut().as_str(), "c");
            second.rotate();
            assert!(pass.next_entry().is_none());
            a
        };
        let c = queue
            .sweep()
            .next_entry()
            .expect("rotated survivor")
            .remove()
            .into_inner();
        assert!(queue.is_empty());
        assert!(queue.sweep().next_entry().is_none());
        [a, b, c]
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(output, ["a", "b", "c"]);
}

#[test]
fn retires_once() {
    let values = Cell::new(Some(0));
    let mut selected = ptr::null_mut();
    let mut queue = Min::try_new(Count::new(3)).expect("shared allocation");
    for (priority, value) in [(30, 3), (10, 1), (20, 2)] {
        let mut entry = queue.vacant().expect("admitted free slot");
        let address = ptr::from_mut(entry.slot().get_mut().write(common::Owner {
            value,
            drops: Counted(&values),
        }));
        if priority == 10 {
            selected = address;
        }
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

#[test]
fn taking_keeps_both_values() {
    let drops = Cell::new(Some(0));
    let mut queue = Min::try_new(Count::new(3)).expect("three original rows");
    for (priority, value) in [("b", 2), ("a", 1), ("c", 3)] {
        let mut entry = queue.vacant().expect("original free row");
        entry.slot().get_mut().write(common::Owner {
            value,
            drops: Counted(&drops),
        });
        unsafe { entry.publish(String::from(priority)) };
    }

    let activity = Tracker::begin();
    let front = queue.front().expect("original ready head");
    assert_eq!(front.priority().as_str(), "b");
    let first = front.take();
    let minimum = queue.minimum().expect("remaining minimum");
    assert_eq!(minimum.priority().as_str(), "a");
    let second = minimum.take();
    assert_eq!(
        activity.finish(),
        common::alloc::system::Activity::default()
    );
    assert_eq!(
        (
            first.0.as_str(),
            first.1.value,
            second.0.as_str(),
            second.1.value
        ),
        ("b", 2, "a", 1)
    );
    assert_eq!(drops.get(), Some(0));

    let activity = Tracker::begin();
    drop(queue);
    assert_eq!(activity.finish().deallocations, 2);
    assert_eq!(drops.get(), Some(1));

    let activity = Tracker::begin();
    drop((first, second));
    assert_eq!(activity.finish().deallocations, 2);
    assert_eq!(drops.get(), Some(3));
}
