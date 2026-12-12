pub mod common;

use std::{cell, mem, ops};

use common::{
    Order,
    alloc::{
        AlignedZst,
        owner::{self, Aligned, AlignedOrder},
        system::Tracker,
    },
};
use o3::alloc::{self, array};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn defaults_preserve_owners() {
    let (built, cold) = Tracker::measure(|| {
        let values: Result<Box<[Box<u16>]>, alloc::Error> = alloc::BoxSliceExt::try_default(3);
        values
    });
    let bytes = 3 * (mem::size_of::<Box<u16>>() + mem::size_of::<u16>());
    assert_eq!(cold, [4, bytes, 0, 0]);
    let mut values = built.expect("outer slice and three default owners");
    *values[0] = 7;
    let ((), freed) = Tracker::measure(move || {
        assert_eq!((*values[0], *values[1], *values[2]), (7, 0, 0));
    });
    assert_eq!(freed, [0, 0, 4, bytes]);
}

#[test]
fn aligned_layouts_match() {
    let (built, cold) = Tracker::measure(|| {
        let boxed: Result<Box<Aligned>, alloc::Exhausted> = alloc::BoxExt::try_new(Aligned(7));
        let slice = array::raw::Block::try_new(3_usize, ()).map(|block| {
            let mut fill = array::raw::Fill::new(block);
            loop {
                fill = match fill.next() {
                    ops::ControlFlow::Continue(vacant) => {
                        let value = Aligned(vacant.index() as u8);
                        vacant.insert(value)
                    }
                    ops::ControlFlow::Break(block) => break block.into_boxed(),
                };
            }
        });
        (boxed, slice)
    });
    let bytes = 4 * mem::size_of::<Aligned>();
    assert_eq!(cold, [2, bytes, 0, 0]);
    let boxed = built.0.expect("aligned box allocation");
    let slice = built.1.expect("aligned slice allocation");
    assert_eq!(boxed.0, 7);
    assert_eq!(
        slice.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(
        boxed.as_ref() as *const Aligned as usize % mem::align_of::<Aligned>(),
        0
    );
    assert_eq!(slice.as_ptr() as usize % mem::align_of::<Aligned>(), 0);

    let ((), freed) = Tracker::measure(|| drop((boxed, slice)));
    assert_eq!(freed, [0, 0, 2, bytes]);
}

#[test]
fn zsts_allocate_nothing() {
    let built = Tracker::assert_idle(|| {
        let boxed: Result<Box<AlignedZst>, alloc::Exhausted> = alloc::BoxExt::try_new(AlignedZst);
        let slice: Result<Box<[AlignedZst]>, alloc::Error> =
            alloc::BoxSliceExt::try_repeat(8, AlignedZst);
        let empty: Result<Box<[Aligned]>, alloc::Error> =
            alloc::BoxSliceExt::try_repeat(0, Aligned(0));
        let values: Result<Vec<AlignedZst>, alloc::Error> = alloc::VecExt::try_new(usize::MAX);
        (boxed, slice, empty, values)
    });
    let boxed = built.0.expect("zero-sized box");
    let slice = built.1.expect("zero-sized slice");
    let empty = built.2.expect("empty slice");
    let values = built.3.expect("zero-sized vector");
    assert_eq!(
        boxed.as_ref() as *const AlignedZst as usize % mem::align_of::<AlignedZst>(),
        0
    );
    assert_eq!(slice.as_ptr() as usize % mem::align_of::<AlignedZst>(), 0);
    assert_eq!(empty.as_ptr() as usize % mem::align_of::<Aligned>(), 0);
    assert_eq!(values.as_ptr().addr() % mem::align_of::<AlignedZst>(), 0);
    assert_eq!(values.capacity(), usize::MAX);
    assert_eq!((slice.len(), empty.len(), values.len()), (8, 0, 0));
}

#[test]
fn array_uninit_keeps_rows() {
    let build = <Box<[u32; 3]> as alloc::BoxArrayExt<_, 3>>::try_uninit;
    let failed = Tracker::assert_idle(|| Tracker::fail_after(0, build));
    assert!(matches!(failed, Err(alloc::Exhausted)));

    let bytes = 3 * mem::size_of::<u32>();
    let (rows, cold) = Tracker::measure(build);
    assert_eq!(cold, [1, bytes, 0, 0]);
    let mut rows = rows.expect("three uninitialized rows must allocate");
    rows[0].write(7);
    rows[2].write(9);
    // SAFETY: only rows 0 and 2 are read, and both were written above.
    let (first, last) = unsafe { (rows[0].assume_init(), rows[2].assume_init()) };
    assert_eq!((first, last), (7, 9));
    let ((), freed) = Tracker::measure(move || {
        let released = rows;
        assert_eq!(released.len(), 3);
    });
    assert_eq!(freed, [0, 0, 1, bytes]);
}

#[test]
fn fills_fixed_array() {
    let rows: Box<[u16; 3]> = alloc::BoxArrayExt::try_repeat(0x1234).expect("three fixed rows");
    assert_eq!(*rows, [0x1234; 3]);
}

#[test]
fn copy_keeps_layout() {
    let source = [Aligned(3), Aligned(7)];
    let (copied, cold) = Tracker::measure(|| {
        let copied: Result<Box<[Aligned]>, alloc::Exhausted> =
            alloc::BoxSliceExt::try_copy(&source);
        copied
    });
    assert_eq!(cold, [1, mem::size_of_val(&source), 0, 0]);
    let copied = (copied).expect("copy must allocate the exact source layout");
    let ((), freed) = Tracker::measure(move || {
        assert_eq!((copied[0].0, copied[1].0), (3, 7));
        assert_eq!(copied.as_ptr() as usize % mem::align_of::<Aligned>(), 0);
        assert_ne!(copied.as_ptr(), source.as_ptr());
    });
    assert_eq!(freed, [0, 0, 1, mem::size_of_val(&source)]);
    assert_eq!(
        mem::size_of::<Result<Box<[Aligned]>, alloc::Exhausted>>(),
        mem::size_of::<Box<[Aligned]>>()
    );
}

#[test]
fn copy_keeps_borrows() {
    let source = [String::from("left"), String::from("right")];
    let values = [source[0].as_str(), source[1].as_str()];
    let copied: Result<Box<[&str]>, alloc::Exhausted> = alloc::BoxSliceExt::try_copy(&values);
    let copied = (copied).expect("copy must retain the borrowed elements");
    assert_eq!(&*copied, values);
    assert_eq!(copied[0].as_ptr(), source[0].as_ptr());
    assert_eq!(copied[1].as_ptr(), source[1].as_ptr());
}

#[test]
fn copy_allocates_no_zsts() {
    let zsts = [AlignedZst; usize::MAX];
    let copied = Tracker::assert_idle(|| {
        let zsts: Result<Box<[AlignedZst]>, alloc::Exhausted> = alloc::BoxSliceExt::try_copy(&zsts);
        let empty: Result<Box<[Aligned]>, alloc::Exhausted> = alloc::BoxSliceExt::try_copy(&[]);
        (zsts, empty)
    });
    let zsts = copied.0.expect("zero-sized copy");
    let empty = copied.1.expect("empty copy");
    assert_eq!((zsts.len(), empty.len()), (usize::MAX, 0));
    assert_eq!(zsts.as_ptr() as usize % mem::align_of::<AlignedZst>(), 0);
    assert_eq!(empty.as_ptr() as usize % mem::align_of::<Aligned>(), 0);
}

#[test]
fn copy_failure_is_inert() {
    let source = [3u64, 7];
    let (copied, activity) = Tracker::activity(|| {
        Tracker::fail_after(0, || {
            let copied: Result<Box<[u64]>, alloc::Exhausted> =
                alloc::BoxSliceExt::try_copy(&source);
            copied
        })
    });
    assert!(matches!(copied, Err(alloc::Exhausted)));
    activity.assert_idle();
    assert_eq!(source, [3, 7]);
}

#[test]
fn init_failure_is_inert() {
    let mut calls = 0;
    let mut init = || {
        calls += 1;
        7_u16
    };
    let (results, activity) = Tracker::activity(|| {
        let overflow: Result<Box<[u16]>, alloc::Error> =
            alloc::BoxSliceExt::try_init(usize::MAX, &mut init);
        let failed: Result<Box<[u16]>, alloc::Error> =
            Tracker::fail_after(0, || alloc::BoxSliceExt::try_init(2, &mut init));
        (overflow, failed)
    });
    assert!(matches!(results.0, Err(alloc::Error::Overflow)));
    assert!(matches!(results.1, Err(alloc::Error::Exhausted)));
    assert_eq!(calls, 0);
    activity.assert_idle();
}

#[test]
fn init_releases_owners() {
    let drops = cell::Cell::new(Some(0));
    let mut calls = 0;
    let ((), activity) = Tracker::measure(|| {
        let block = array::raw::Block::try_new(4_usize, ()).expect("four initialized owners");
        let mut fill = array::raw::Fill::new(block);
        let values: Box<[owner::Owner<'_>]> = loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    calls += 1;
                    let value = Box::new(vacant.index() + 1);
                    vacant.insert(owner::Owner {
                        drops: &drops,
                        value,
                    })
                }
                ops::ControlFlow::Break(block) => break block.into_boxed(),
            };
        };
        assert_eq!(values.len(), 4);
    });
    assert_eq!(calls, 4);
    assert_eq!(drops.get(), Some(1234));
    let bytes = 4 * (mem::size_of::<owner::Owner<'_>>() + mem::size_of::<usize>());
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn block_owns_elements() {
    let drops = cell::Cell::new(Some(0));
    let (block, activity) = Tracker::measure(|| {
        array::raw::Block::try_new(3_usize, Order(&drops, 4)).map(|block| {
            let mut fill = array::raw::Fill::new(block);
            loop {
                fill = match fill.next() {
                    ops::ControlFlow::Continue(vacant) => {
                        let value = Order(&drops, vacant.index() as u64 + 1);
                        vacant.insert(value)
                    }
                    ops::ControlFlow::Break(block) => break block,
                };
            }
        })
    });
    let mut block = block.expect("initialized element allocation");
    let bytes = 3 * mem::size_of::<Order<'_>>();
    assert_eq!(activity, [1, bytes, 0, 0]);
    assert_eq!(*block.extent(), 3);
    assert_eq!(block.state().1, 4);
    block[1].1 = 5;
    let ((), released) = Tracker::measure(move || {
        assert_eq!(block.iter().map(|value| value.1).sum::<u64>(), 9);
    });
    assert_eq!(drops.get(), Some(1534));
    assert_eq!(released, [0, 0, 1, bytes]);
}

#[test]
fn block_zero_size() {
    let mut calls = 0;
    let ((), activity) = Tracker::activity(|| {
        let block = array::raw::Block::try_new(0_usize, ()).expect("empty allocation");
        let mut fill = array::raw::Fill::new(block);
        let empty = loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    calls += 1;
                    vacant.insert(0_u64)
                }
                ops::ControlFlow::Break(block) => break block,
            };
        };
        assert!(empty.is_empty());
        assert_eq!(calls, 0);
        let block = array::raw::Block::try_new(7_usize, ()).expect("zero-sized allocation");
        let mut fill = array::raw::Fill::new(block);
        let zst = loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    assert_eq!(vacant.index(), calls);
                    calls += 1;
                    vacant.insert(AlignedZst)
                }
                ops::ControlFlow::Break(block) => break block,
            };
        };
        assert_eq!(zst.len(), 7);
        assert_eq!(zst.as_ptr().addr() % mem::align_of::<AlignedZst>(), 0);
    });
    assert_eq!(calls, 7);
    activity.assert_idle();
}

#[test]
fn block_vec_owners() {
    let drops = cell::Cell::new(Some(0));
    let block = array::raw::Block::try_new(3_usize, ()).expect("owner allocation");
    let mut fill = array::raw::Fill::new(block);
    let block = loop {
        fill = match fill.next() {
            ops::ControlFlow::Continue(vacant) => {
                let value = AlignedOrder(Order(&drops, vacant.index() as u64 + 1));
                vacant.insert(value)
            }
            ops::ControlFlow::Break(block) => break block,
        };
    };
    let pointer = block.as_ptr();
    let values = Tracker::assert_idle(|| block.into_vec());
    assert_eq!(values.as_ptr(), pointer);
    assert!(values.as_ptr().is_aligned());
    assert_eq!((values.len(), values.capacity()), (3, 3));
    let order = values.iter().map(|AlignedOrder(Order(_, value))| *value);
    assert!(order.eq(1..=3));
    assert_eq!(drops.get(), Some(0));

    let ((), released) = Tracker::measure(|| drop(values));
    assert_eq!(drops.get(), Some(123));
    assert_eq!(released, [0, 0, 1, 3 * mem::size_of::<AlignedOrder<'_>>()]);
}

#[test]
fn block_vec_zero_size() {
    Tracker::assert_idle(|| {
        let empty = array::raw::Block::try_new(0_usize, ())
            .expect("empty backing")
            .repeat_with(|| Aligned(0));
        let pointer = empty.as_ptr();
        let empty = empty.into_vec();
        assert_eq!(empty.as_ptr(), pointer);
        assert_eq!((empty.len(), empty.capacity()), (0, 0));

        let zst = array::raw::Block::try_new(7_usize, ())
            .expect("zero-sized backing")
            .repeat_with(|| AlignedZst);
        let pointer = zst.as_ptr();
        let zst = zst.into_vec();
        assert_eq!(zst.as_ptr(), pointer);
        assert_eq!(zst.as_ptr().addr() % mem::align_of::<AlignedZst>(), 0);
        assert_eq!((zst.len(), zst.capacity()), (7, usize::MAX));

        let maximum =
            array::raw::Block::<mem::MaybeUninit<AlignedZst>, usize>::try_new(usize::MAX, ())
                .expect("maximum zero-sized backing")
                .into_vec();
        assert_eq!(
            (maximum.len(), maximum.capacity()),
            (usize::MAX, usize::MAX)
        );
        assert_eq!(maximum.as_ptr().addr() % mem::align_of::<AlignedZst>(), 0);
    });
}

#[test]
fn slice_plan() {
    let plan = {
        let source = [Aligned(3), Aligned(7)];
        array::Plan::from_slice(&source)
    };
    assert!(matches!(
        Tracker::fail_after(0, || plan.try_vec()),
        Err(alloc::Exhausted)
    ));
    let (values, activity) = Tracker::measure(|| plan.try_vec());
    let values = values.expect("retained source layout");
    assert!(values.is_empty());
    assert_eq!(values.capacity(), 2);
    assert_eq!(values.as_ptr().addr() % mem::align_of::<Aligned>(), 0);
    let bytes = 2 * mem::size_of::<Aligned>();
    assert_eq!(activity, [1, bytes, 0, 0]);
    let ((), released) = Tracker::measure(|| drop(values));
    assert_eq!(released, [0, 0, 1, bytes]);
}

#[test]
fn writer_drops_prefix() {
    let drops = cell::Cell::new(Some(0));
    let ((), activity) = Tracker::measure(|| {
        let block = array::raw::Block::try_new(3_usize, Order(&drops, 9)).expect("backing");
        let mut fill = array::raw::Fill::new(block);
        for value in 1..=2 {
            let ops::ControlFlow::Continue(vacant) = fill.next() else {
                panic!("the third position is still vacant");
            };
            assert_eq!(vacant.index() as u64 + 1, value);
            fill = vacant.insert(Order(&drops, value));
        }
    });
    let bytes = 3 * mem::size_of::<Order<'_>>();
    assert_eq!(activity, [1, bytes, 1, bytes]);
    assert_eq!(drops.get(), Some(129));
}

#[test]
fn blank_fills_block() {
    let block = array::raw::Block::try_new(4_usize, ()).expect("backing");
    let block: array::raw::Block<cell::Cell<Option<u8>>, usize> =
        array::raw::Fill::new(block).blank();
    assert!(block.iter().all(|value| value.get().is_none()));
    let boxed: Box<[[u16; 2]]> = alloc::BoxSliceExt::try_blank(3).expect("blank slice");
    assert_eq!(*boxed, [[0, 0]; 3]);
}
