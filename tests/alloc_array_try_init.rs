pub mod common;

use std::{cell::Cell, hint, iter, mem};

use common::{Order, alloc::system::Tracker};
use o3::alloc::array;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_final_addresses() {
    let bytes = 3 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let block = array::raw::Block::<mem::MaybeUninit<usize>, _>::try_new(3usize, ())
            .expect("allocation");
        let block = block
            .try_init(|slot| Ok::<_, ()>(slot.as_ptr().addr()))
            .expect("initialization");
        for value in hint::black_box(&*block) {
            assert_eq!(*value, std::ptr::from_ref(value).addr());
        }
    });
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn failure_drops_prefix() {
    let drops = Cell::new(Some(0));
    let mut digit = 0;
    let bytes = 4 * mem::size_of::<Order<'_>>();
    let (result, activity) = Tracker::measure(|| {
        let drops = &drops;
        let factory = Order(drops, 8);
        let block = array::raw::Block::try_new(4usize, Order(drops, 9)).expect("allocation");
        block.try_init(move |_| {
            let _ = &factory;
            digit += 1;
            if digit == 3 {
                Err(17u8)
            } else {
                Ok(Order(drops, digit))
            }
        })
    });
    assert!(matches!(result, Err(17)));
    assert_eq!(drops.get(), Some(1289));
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn status_drops_value() {
    let drops = Cell::new(Some(0));
    let bytes = 4 * mem::size_of::<Order<'_>>();
    let (result, activity) = Tracker::measure(|| {
        let drops = &drops;
        let factory = Order(drops, 8);
        let mut block = array::raw::Block::try_new(4usize, Order(drops, 9)).expect("allocation");
        // SAFETY: the third position is in bounds. Initialize only its scalar field so
        // the source can observe the write without reading an uninitialized Order.
        let third = unsafe { &raw mut (*block.as_mut_ptr().add(2).cast::<Order<'_>>()).1 };
        unsafe { third.write(0) };
        let third = hint::black_box(third);
        let mut digits = 1..=4;
        let values = iter::from_fn(move || {
            let _ = &factory;
            // SAFETY: the block is live and this field is initialized between writes.
            if unsafe { third.read() } == 3 {
                return Some(Err(17u8));
            }
            digits.next().map(|digit| {
                assert!(digit <= 3);
                Ok(Order(drops, digit))
            })
        });
        // SAFETY: at most four values can be produced, in order.
        unsafe { block.try_fill(values) }
    });
    assert!(matches!(result, Err(17)));
    assert_eq!(drops.get(), Some(12389));
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn clones_slice() {
    for (source, expected, count) in [(&[][..], 0, 0), (&[3u8, 1, 2][..], 312, 1)] {
        let mut seen = 0;
        let ((), activity) = Tracker::measure(|| {
            let block = array::raw::Block::try_clone(source, |value| {
                seen = seen * 10 + usize::from(*value);
                Ok(*value)
            })
            .expect("clone");
            assert_eq!(&*block, source);
        });
        assert_eq!(seen, expected);
        assert_eq!(activity, [count, source.len(), count, source.len()]);
    }
}
