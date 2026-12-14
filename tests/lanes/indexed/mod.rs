mod exact;
mod layout;
mod owned;
mod shared;
mod slab;
mod tagged;

use o3::depot::{Bounds, queue::indexed::fifo};

#[test]
fn rejects_bounds() {
    for capacity in [0, 1, 3] {
        let mut list = fifo::List::<u64, u32>::try_new(capacity).expect("list");
        for index in [capacity as u32, u32::MAX] {
            let error = list.try_entry(index).err().expect("outside list");
            assert_eq!(error, Bounds { index, capacity });
            assert!(list.is_empty());
        }
        drop(list);
        let store = fifo::raw::Store::<u64, (), 1, ()>::try_new(capacity).expect("store");
        for index in [capacity, usize::MAX] {
            let error = store.try_entry(index).err().expect("outside store");
            assert_eq!(error, Bounds { index, capacity });
        }
        assert!(store.queue::<0>().next().is_none());
    }
}
