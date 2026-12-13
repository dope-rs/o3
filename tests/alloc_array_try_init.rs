pub mod common;

use std::{cell::Cell, hint, mem, ops::ControlFlow, ptr};

use common::{
    Order,
    alloc::{Rows, system::Tracker},
};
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
        for _ in 0..3 {
            let mut vacant = fill.next().continue_value().expect("address");
            let value = vacant.as_mut_ptr().as_ptr().addr();
            fill = vacant.insert(value);
        }
        let block = fill.next().break_value().expect("complete");
        for value in hint::black_box(&*block) {
            assert_eq!(*value, ptr::from_ref(value).addr());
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
        for _ in 0..2 {
            let vacant = fill.next().continue_value().expect("entry");
            let digit = vacant.index() as u64 + 1;
            fill = vacant.insert(Order(&drops, digit));
        }
        let vacant = fill.next().continue_value().expect("partial");
        assert_eq!(vacant.index(), 2);
        let values = vacant.into_vec();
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
    for _ in 0..3 {
        let vacant = fill.next().continue_value().expect("entry");
        let digit = vacant.index() as u64 + 1;
        fill = vacant.insert(Order(&drops, digit));
    }
    let values = fill.next().break_value().expect("complete");
    assert_eq!(values.len(), 3);
    unsafe { ptr::drop_in_place(values) };
    assert_eq!(drops.get(), Some(123));
}

#[test]
fn lent_array_drops_prefix() {
    let drops = Cell::new(Some(0));
    let mut storage = [const { mem::MaybeUninit::<Order<'_>>::uninit() }; 3];
    let mut fill = array::raw::Fill::new(&mut storage);
    for _ in 0..2 {
        let vacant = fill.next().continue_value().expect("entry");
        let digit = vacant.index() as u64 + 1;
        fill = vacant.insert(Order(&drops, digit));
    }
    assert_eq!(fill.next().continue_value().expect("partial").index(), 2);
    assert_eq!(drops.get(), Some(12));
}

#[test]
fn failure_drops_prefix() {
    let bytes = 4 * mem::size_of::<Order<'_>>();
    for (observe, expected) in [(false, 1298), (true, 12398)] {
        let drops = Cell::new(Some(0));
        let (result, activity) = Tracker::measure(|| {
            let drops = &drops;
            let factory = Order(drops, 8);
            let mut block =
                array::raw::Block::try_new(4usize, Order(drops, 9)).expect("allocation");
            let third = if observe {
                // SAFETY: the third position is in bounds. Initialize only its scalar field so
                // the source can observe the write without reading an uninitialized Order.
                let third = unsafe { &raw mut (*block.as_mut_ptr().add(2).cast::<Order<'_>>()).1 };
                unsafe { third.write(0) };
                Some(hint::black_box(third))
            } else {
                None
            };
            let mut values = (1..=4).map(move |digit| {
                let _ = &factory;
                // SAFETY: the block is live and this field is initialized between writes.
                if third.map_or(digit, |slot| unsafe { slot.read() }) == 3 {
                    return Err(17u8);
                }
                assert!(digit <= 3);
                Ok(Order(drops, digit))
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
        assert!(matches!(result, Err(17u8)));
        assert_eq!(drops.get(), Some(expected));
        assert_eq!(activity, [1, bytes, 1, bytes]);
    }
}

#[test]
fn clones_slice() {
    for (source, expected, count) in [(&[][..], 0, 0), (&[3u8, 1, 2][..], 312, 1)] {
        let mut seen = 0;
        let ((), activity) = Tracker::measure(|| {
            let block = array::Plan::from_slice(source)
                .try_allocate(())
                .expect("clone");
            let values = source.iter().copied().inspect(|&value| {
                seen = seen * 10 + usize::from(value);
            });
            let block = Rows::fill(block, values).expect("exact slice");
            assert_eq!(&*block, source);
        });
        assert_eq!(seen, expected);
        assert_eq!(activity, [count, source.len(), count, source.len()]);
    }
}
