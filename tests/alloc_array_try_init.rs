pub mod common;

use std::{cell::Cell, hint, iter, mem, ops::ControlFlow, ptr};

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
        let mut fill = array::raw::Fill::new(block);
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(mut vacant) => {
                    let value = vacant.as_mut_ptr().as_ptr().addr();
                    vacant.insert(value)
                }
                ControlFlow::Break(block) => break block,
            };
        };
        for value in hint::black_box(&*block) {
            assert_eq!(*value, std::ptr::from_ref(value).addr());
        }
    });
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn prefix_into_vec() {
    let drops = Cell::new(Some(0));
    let bytes = 4 * mem::size_of::<Order<'_>>();
    let ((), activity) = Tracker::measure(|| {
        let block = array::raw::Block::try_new(4usize, ()).expect("allocation");
        let mut fill = array::raw::Fill::new(block);
        let values = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) if vacant.index() == 2 => break vacant.into_vec(),
                ControlFlow::Continue(vacant) => {
                    let digit = vacant.index() as u64 + 1;
                    vacant.insert(Order(&drops, digit))
                }
                ControlFlow::Break(block) => break block.into_vec(),
            };
        };
        assert_eq!((values.len(), values.capacity()), (2, 4));
    });
    assert_eq!(drops.get(), Some(12));
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn fills_lent_slice() {
    let drops = Cell::new(Some(0));
    let mut storage = [const { mem::MaybeUninit::<Order<'_>>::uninit() }; 4];
    let mut fill = array::raw::Fill::new(&mut storage[..3]);
    let values = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let digit = vacant.index() as u64 + 1;
                vacant.insert(Order(&drops, digit))
            }
            ControlFlow::Break(values) => break values,
        };
    };
    assert_eq!(values.len(), 3);
    for value in values {
        unsafe { ptr::drop_in_place(value) };
    }
    assert_eq!(drops.get(), Some(123));
}

#[test]
fn lent_array_drops_prefix() {
    let drops = Cell::new(Some(0));
    let mut storage = [const { mem::MaybeUninit::<Order<'_>>::uninit() }; 3];
    let mut fill = array::raw::Fill::new(&mut storage);
    let full = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) if vacant.index() == 2 => break false,
            ControlFlow::Continue(vacant) => {
                let digit = vacant.index() as u64 + 1;
                vacant.insert(Order(&drops, digit))
            }
            ControlFlow::Break(_) => break true,
        };
    };
    assert!(!full);
    assert_eq!(drops.get(), Some(12));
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
        let mut fill = array::raw::Fill::new(block);
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let _ = &factory;
                    digit += 1;
                    if digit == 3 {
                        return Err(17u8);
                    }
                    vacant.insert(Order(drops, digit))
                }
                ControlFlow::Break(block) => return Ok(block),
            };
        }
    });
    assert!(matches!(result, Err(17)));
    assert_eq!(drops.get(), Some(1298));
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
        let mut values = iter::from_fn(move || {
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
        let mut fill = array::raw::Fill::new(block);
        loop {
            let vacant = match fill.next() {
                ControlFlow::Continue(vacant) => vacant,
                ControlFlow::Break(block) => return Ok(block),
            };
            fill = vacant.insert(values.next().expect("the source fails first")?);
        }
    });
    assert!(matches!(result, Err(17)));
    assert_eq!(drops.get(), Some(12398));
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn clones_slice() {
    for (source, expected, count) in [(&[][..], 0, 0), (&[3u8, 1, 2][..], 312, 1)] {
        let mut seen = 0;
        let ((), activity) = Tracker::measure(|| {
            let block = array::Plan::from_slice(source)
                .try_allocate(())
                .expect("clone");
            let mut fill = array::raw::Fill::new(block);
            let block = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => {
                        let value = source[vacant.index()];
                        seen = seen * 10 + usize::from(value);
                        vacant.insert(value)
                    }
                    ControlFlow::Break(block) => break block,
                };
            };
            assert_eq!(&*block, source);
        });
        assert_eq!(seen, expected);
        assert_eq!(activity, [count, source.len(), count, source.len()]);
    }
}
