pub mod common;

use std::num::NonZero;

use common::{alloc::system::Tracker, depot::queue::ring::Fill as _};
use o3::{
    alloc,
    depot::{capacity::Count, queue::ring},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn reuses_front() {
    for capacity in [Count::new(2), Count::new(4)] {
        let bytes = capacity.get() * size_of::<[usize; 3]>();
        let (created, alloc) = Tracker::measure(|| ring::Fifo::try_new(capacity));
        assert_eq!(alloc, [1, bytes, 0, 0]);
        let mut queue = created.expect("queue");
        Tracker::assert_idle(|| {
            queue.fill([[1_usize, 0, 0]]);
            queue.vacant().expect("space").push_front([0; 3]);
            let mut front = queue.front_entry().expect("front");
            assert_eq!(*front.get(), [0; 3]);
            front.get_mut()[0] = 3;
            let (value, vacant) = front.take();
            let order = if capacity.get() == 2 {
                vacant.push_front(value);
                [3, 1]
            } else {
                vacant.push_back(value);
                [1, 3]
            };
            for expected in order {
                assert_eq!(queue.pop_front(), Some([expected, 0, 0]));
            }
            assert!(queue.front_entry().is_none());
        });
        let release = Tracker::begin();
        drop(queue);
        release.assert_freed(1, bytes);
    }
}

#[test]
fn ring_initializes_once() {
    for capacity in [1, 4] {
        let capacity = NonZero::new(capacity).expect("positive ring extent");
        for first in [None, Some([7u64; 3])] {
            let (queue, activity) = Tracker::measure(|| ring::Fifo::try_with(capacity, first));
            let mut queue = queue.expect("one backing allocation");
            assert_eq!(activity, [1, capacity.get() as usize * 24, 0, 0]);
            assert_eq!(queue.capacity(), capacity.get() as usize);
            assert_eq!(queue.len(), usize::from(first.is_some()));
            assert_eq!(queue.pop_front(), first);
            queue.vacant().expect("reuse").push_front([8; 3]);
            assert_eq!(queue.pop_front(), Some([8; 3]));
        }
    }
}

#[test]
fn ring_rejects_allocation() {
    let first = vec![7u8; 3];
    let (result, activity) = Tracker::measure(|| {
        Tracker::fail_after(0, || ring::Fifo::try_with(NonZero::<u32>::MIN, Some(first)))
    });
    assert!(matches!(result, Err(alloc::Error::Exhausted)));
    assert_eq!(activity, [0, 0, 1, 3]);
}

#[test]
fn handles_zst_capacity() {
    for first in [None, Some(())] {
        let queue = Tracker::assert_idle(|| ring::Fifo::try_with(NonZero::<u32>::MAX, first));
        let mut queue = queue.expect("ZST");
        if first.is_none() {
            queue.vacant().expect("space").push_front(());
            queue.fill([()]);
            assert_eq!(queue.len(), 2);
            assert_eq!((&mut queue).into_iter().count(), 2);
            assert_eq!(queue.pop_front(), Some(()));
        }
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.pop_front(), Some(()));
    }
}
