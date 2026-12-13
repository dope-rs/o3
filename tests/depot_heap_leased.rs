pub mod common;

use common::alloc::{owner::Aligned, system::Tracker, tail::Entry};
use o3::{alloc, depot::heap::leased::Storage};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn admits_timer_extent() -> Result<(), alloc::Error> {
    let idle = Tracker::begin();
    for (capacity, error) in [
        (u32::MAX as usize - 1, alloc::Error::Overflow),
        (u32::MAX as usize, alloc::Error::Overflow),
        (1, alloc::Error::Exhausted),
    ] {
        let result = Tracker::fail_after(0, || Storage::<Aligned, Entry>::try_new(capacity));
        assert_eq!(result.err(), Some(error));
    }
    const WIDTH: usize = 1 << (usize::BITS / 2);
    let huge = Tracker::fail_after(0, || Storage::<(), [u8; WIDTH]>::try_new(WIDTH / 2));
    assert_eq!(huge.err(), Some(alloc::Error::Overflow));
    Tracker::fail_after(0, || Storage::<(), ()>::try_new(0))?;
    idle.finish().assert_idle();
    for (capacity, bytes) in [(0, 0), (1, 512), (3, 1024)] {
        let count = usize::from(capacity != 0);
        let (store, cold) = Tracker::measure(|| {
            Tracker::fail_after(count, || Storage::<Aligned, Entry>::try_new(capacity))
        });
        assert_eq!(cold, [count, bytes, 0, 0]);
        let lifetime = Tracker::begin();
        drop(store?);
        lifetime.assert_freed(count, bytes);
    }
    Ok(())
}
