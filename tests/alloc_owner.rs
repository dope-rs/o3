pub mod common;

use std::{cell, iter, mem, ptr};

use common::{
    Order,
    alloc::{
        AlignedZst, Rows,
        owner::{self, Aligned, AlignedOrder},
        system::Tracker,
    },
};
use o3::alloc::{self, Global, array};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn defaults_preserve_owners() {
    let (built, cold) = Tracker::measure(|| Global.try_default::<Box<u16>>(3));
    let bytes = 3 * (mem::size_of::<Box<u16>>() + mem::size_of::<u16>());
    assert_eq!(cold, [4, bytes, 0, 0]);
    let mut values = built.expect("outer slice and three default owners");
    *values[0] = 7;
    let freed = Tracker::begin();
    assert_eq!((*values[0], *values[1], *values[2]), (7, 0, 0));
    drop(values);
    freed.assert_freed(4, bytes);
}

#[test]
fn aligned_layouts_match() {
    let ((boxed, slice), cold) = Tracker::measure(|| {
        let boxed = Global.try_box(Aligned(7)).expect("aligned box allocation");
        let block = array::raw::Block::try_new(3, ()).expect("aligned slice");
        let slice = Rows::fill(block, (0..3).map(Aligned))
            .expect("whole slice")
            .into_boxed();
        (boxed, slice)
    });
    let bytes = 4 * mem::size_of::<Aligned>();
    assert_eq!(cold, [2, bytes, 0, 0]);
    assert_eq!(boxed.0, 7);
    assert!(slice.iter().map(|entry| entry.0).eq([0, 1, 2]));
    assert!(ptr::from_ref(boxed.as_ref()).is_aligned());
    assert!(slice.as_ptr().is_aligned());

    let ((), freed) = Tracker::measure(|| drop((boxed, slice)));
    assert_eq!(freed, [0, 0, 2, bytes]);
}

#[test]
fn zsts_allocate_nothing() -> Result<(), alloc::Error> {
    let idle = Tracker::begin();
    let boxed = Global.try_box(AlignedZst)?;
    let slice = Global.try_repeat(8, AlignedZst)?;
    let empty = Global.try_repeat(0, Aligned(0))?;
    let values = Global.try_vec::<AlignedZst>(usize::MAX)?;
    idle.finish().assert_idle();
    assert!(ptr::from_ref(boxed.as_ref()).is_aligned());
    assert!(slice.as_ptr().is_aligned());
    assert!(empty.as_ptr().is_aligned());
    assert!(values.as_ptr().is_aligned());
    assert_eq!(values.capacity(), usize::MAX);
    assert_eq!((slice.len(), empty.len(), values.len()), (8, 0, 0));
    Ok(())
}

#[test]
fn array_uninit_keeps_rows() {
    let build = || Global.try_fixed::<u32, 3>();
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
    let freed = Tracker::begin();
    assert_eq!(rows.len(), 3);
    drop(rows);
    freed.assert_freed(1, bytes);
}

#[test]
fn fills_fixed_array() {
    let rows: Box<[u16; 3]> = Global.try_filled(0x1234).expect("three fixed rows");
    assert_eq!(*rows, [0x1234; 3]);
}

#[test]
fn copy_keeps_layout() {
    let source = [Aligned(3), Aligned(7)];
    let (copied, cold) = Tracker::measure(|| Global.try_copy(&source));
    assert_eq!(cold, [1, mem::size_of_val(&source), 0, 0]);
    let copied = copied.expect("copy must allocate the exact source layout");
    let freed = Tracker::begin();
    assert_eq!(*copied, source);
    assert!(copied.as_ptr().is_aligned());
    assert_ne!(copied.as_ptr(), source.as_ptr());
    drop(copied);
    freed.assert_freed(1, mem::size_of_val(&source));
    assert_eq!(
        mem::size_of::<Result<Box<[Aligned]>, alloc::Exhausted>>(),
        mem::size_of::<Box<[Aligned]>>()
    );
}

#[test]
fn copy_keeps_borrows() {
    let source = [String::from("left"), String::from("right")];
    let values = [source[0].as_str(), source[1].as_str()];
    let copied = Global
        .try_copy(&values)
        .expect("copy must retain the borrowed elements");
    assert_eq!(&*copied, values);
    assert_eq!(copied[0].as_ptr(), source[0].as_ptr());
    assert_eq!(copied[1].as_ptr(), source[1].as_ptr());
}

#[test]
fn copy_allocates_no_zsts() -> Result<(), alloc::Exhausted> {
    let idle = Tracker::begin();
    let zsts = Global.try_copy(&[AlignedZst; usize::MAX])?;
    let empty = Global.try_copy::<Aligned>(&[])?;
    idle.finish().assert_idle();
    assert_eq!((zsts.len(), empty.len()), (usize::MAX, 0));
    assert!(zsts.as_ptr().is_aligned());
    assert!(empty.as_ptr().is_aligned());
    Ok(())
}

#[test]
fn copy_failure_is_inert() {
    let source = [3u64, 7];
    let copied = Tracker::assert_idle(|| Tracker::fail_after(0, || Global.try_copy(&source)));
    assert!(matches!(copied, Err(alloc::Exhausted)));
    assert_eq!(source, [3, 7]);
}

#[test]
fn init_failure_is_inert() {
    owner::CALLS.set(0);
    let overflow = Tracker::assert_idle(|| Global.try_default::<owner::Counted>(usize::MAX));
    let failed =
        Tracker::assert_idle(|| Tracker::fail_after(0, || Global.try_default::<owner::Counted>(2)));
    assert!(matches!(overflow, Err(alloc::Error::Overflow)));
    assert!(matches!(failed, Err(alloc::Error::Exhausted)));
    assert_eq!(owner::CALLS.get(), 0);
}

#[test]
fn init_releases_owners() {
    let drops = cell::Cell::new(Some(0));
    let ((), activity) = Tracker::measure(|| {
        let block = array::raw::Block::try_new(4_usize, ()).expect("four initialized owners");
        let owners = (1..=4).map(|value| owner::Owner::new(&drops, value));
        let values = Rows::fill(block, owners).expect("four owners").into_boxed();
        assert_eq!(values.len(), 4);
    });
    assert_eq!(drops.get(), Some(1234));
    let bytes = 4 * (mem::size_of::<owner::Owner<'_>>() + mem::size_of::<usize>());
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn block_owns_elements() {
    let drops = cell::Cell::new(Some(0));
    let (block, activity) = Tracker::measure(|| {
        let block = array::raw::Block::try_new(3, Order(&drops, 4)).expect("three slots");
        Rows::fill(block, (1..=3).map(|value| Order(&drops, value)))
    });
    let mut block = block.expect("initialized element allocation");
    let bytes = 3 * mem::size_of::<Order<'_>>();
    assert_eq!(activity, [1, bytes, 0, 0]);
    assert_eq!(*block.extent(), 3);
    assert_eq!(block.state().1, 4);
    block[1].1 = 5;
    let released = Tracker::begin();
    assert_eq!(block.iter().map(|value| value.1).sum::<u64>(), 9);
    drop(block);
    assert_eq!(drops.get(), Some(1534));
    released.assert_freed(1, bytes);
}

#[test]
fn block_zero_size() {
    Tracker::assert_idle(|| {
        let block = array::raw::Block::try_new(0_usize, ()).expect("empty allocation");
        let empty = Rows::fill(block, iter::empty::<u64>()).expect("no vacancies");
        assert!(empty.is_empty());
        let block = array::raw::Block::try_new(7_usize, ()).expect("zero-sized allocation");
        let zst = Rows::fill(block, iter::repeat_n(AlignedZst, 7)).expect("seven vacancies");
        assert_eq!(zst.len(), 7);
        assert!(zst.as_ptr().is_aligned());
    });
}

fn check_vec<T>(block: array::raw::Block<T, usize>, shape: (usize, usize)) -> Vec<T> {
    let pointer = block.as_ptr();
    let values = block.into_vec();
    assert_eq!(values.as_ptr(), pointer);
    assert!(values.as_ptr().is_aligned());
    assert_eq!((values.len(), values.capacity()), shape);
    values
}

#[test]
fn block_vec_owners() {
    let drops = cell::Cell::new(Some(0));
    let block = array::raw::Block::try_new(3_usize, ()).expect("owner allocation");
    let owners = (1..=3).map(|value| AlignedOrder(Order(&drops, value)));
    let block = Rows::fill(block, owners).expect("three owners");
    let values = Tracker::assert_idle(|| check_vec(block, (3, 3)));
    let order = values.iter().map(|AlignedOrder(Order(_, value))| *value);
    assert!(order.eq(1..=3));
    assert_eq!(drops.get(), Some(0));

    let ((), released) = Tracker::measure(|| drop(values));
    assert_eq!(drops.get(), Some(123));
    assert_eq!(released, [0, 0, 1, 3 * mem::size_of::<AlignedOrder<'_>>()]);
}

#[test]
fn block_vec_zero_size() -> Result<(), alloc::Error> {
    Tracker::assert_idle(|| {
        let empty = array::raw::Block::try_new(0, ())?.repeat(Aligned(0));
        check_vec(empty, (0, 0));
        let zst = array::raw::Block::try_new(7, ())?.repeat(AlignedZst);
        check_vec(zst, (7, usize::MAX));
        let maximum = array::raw::Block::try_new(usize::MAX, ())?;
        check_vec::<mem::MaybeUninit<AlignedZst>>(maximum, (usize::MAX, usize::MAX));
        Ok(())
    })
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
    assert!(values.as_ptr().is_aligned());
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
            let vacant = fill.next().continue_value().expect("vacant position");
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
    let boxed: Box<[[u16; 2]]> = Global.try_blank(3).expect("blank slice");
    assert_eq!(*boxed, [[0, 0]; 3]);
}
