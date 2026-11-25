pub mod common;

use std::cell::Cell;

use common::{Counted, alloc::system::Tracker};
use o3::depot::{capacity::Count, heap::queue};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn owns_two_orders_and_one_bounded_pass() {
    let (created, counts) = Tracker::measure(|| queue::Min::<u64, String>::try_new(Count::new(3)));
    let mut queue = created.expect("three resident slots");
    assert_eq!(counts[0], 1);
    assert_eq!(queue.capacity(), 3);
    assert!(queue.sweep().is_empty());

    let input = [String::from("a"), String::from("b"), String::from("c")];
    let (output, counts) = Tracker::measure(|| {
        for (priority, value) in [30, 10, 20].into_iter().zip(input) {
            queue.vacant().expect("original free slot").push_back(priority, value);
        }
        assert!(queue.vacant().is_none());
        assert_eq!(queue.min(), Some(&10));
        {
            let pass = queue.sweep();
            assert_eq!(pass.len(), 3);
        }
        assert_eq!(queue.len(), 3);
        {
            let mut pass = queue.sweep();
            for expected in ["a", "b", "c"] {
                let mut front = pass.next().expect("initial cardinality");
                assert_eq!(front.get_mut().as_str(), expected);
                front.move_to_back();
            }
            assert!(pass.next().is_none());
        }
        let (priority, b) = queue.min_entry().expect("minimum").pop();
        assert_eq!(priority, 10);
        let a = {
            let mut pass = queue.sweep();
            assert_eq!(pass.len(), 2);
            let (priority, a) = pass.next().expect("first admitted head").remove();
            assert_eq!(priority, 30);
            let mut second = pass.next().expect("remaining admitted head");
            assert_eq!(second.get_mut().as_str(), "c");
            second.move_to_back();
            assert!(pass.next().is_none());
            a
        };
        let (priority, c) = queue.front().expect("rotated survivor").remove();
        assert_eq!(priority, 20);
        assert!(queue.is_empty());
        assert!(queue.sweep().next().is_none());
        [a, b, c]
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(output, ["a", "b", "c"]);
}

#[test]
fn ordering_and_retirement_preserve_both_owners() {
    use common::depot::heap::observed::Priority;

    let comparisons = Cell::new(0);
    let priorities = Cell::new(0);
    let values = Cell::new(Some(0));
    let compare = || {
        assert_eq!((priorities.get(), values.get()), (0, Some(0)));
        comparisons.set(comparisons.get() + 1);
    };
    let release = || priorities.set(priorities.get() + 1);
    let mut queue = queue::Min::try_new(Count::new(3)).expect("shared heap and resident allocation");
    for (priority, value) in [(30, 3), (10, 1), (20, 2)] {
        queue.vacant().expect("admitted free slot").push_back(
            Priority::new(priority, &compare, &release),
            common::Owner { value, drops: Counted(&values) },
        );
    }
    let removed = queue.min_entry().expect("minimum retains its known position").pop();
    assert_eq!((removed.0.value, removed.1.value), (10, 1));
    assert_ne!(comparisons.get(), 0);
    assert_eq!((priorities.get(), values.get()), (0, Some(0)));
    drop(queue);
    assert_eq!((priorities.get(), values.get()), (2, Some(2)));
    drop(removed);
    assert_eq!((priorities.get(), values.get()), (3, Some(3)));
}
