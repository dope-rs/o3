pub mod common;

use std::{
    alloc::{Layout, LayoutError},
    array::from_fn,
    cell, hint, mem, num,
    rc::Rc,
};

use common::alloc::{
    AlignedZst, Rows, Wrapped,
    owner::{Aligned, Owner},
    system::Tracker,
};
use o3::alloc::{self, array, array::Plan, plane, raw::Shape as _};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Split<R, T, E = ()> = alloc::raw::Columns<R, T, E, (), u32, u32>;
type Four = alloc::raw::Columns<u32, mem::MaybeUninit<u64>, u8, u16, usize>;

#[test]
fn planes_own_roots() {
    let drops = cell::Cell::new(Some(0));
    let owner = Rc::new(());
    let weak = Rc::downgrade(&owner);
    let plan = Split::<Owner<'_>, u64>::try_split(3, 2).expect("representable plane layouts");
    let bytes = plan.layout().size() + 4 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let memory = alloc::raw::Uninit::try_new(plan).expect("two planes");
        let memory = Rows::roots(memory, &drops, &owner).expect("three roots");
        let mut fill = memory.fill::<plane::Tail>();
        for value in [10, 11] {
            let vacant = fill.next().continue_value().expect("tail");
            assert!(weak.upgrade().is_some());
            assert_eq!(vacant.index() as u64 + 10, value);
            fill = vacant.insert(value);
        }
        let block = fill
            .next()
            .break_value()
            .expect("tail complete")
            .finish(Owner::new(&drops, 9));
        drop(owner);
        assert!(weak.upgrade().is_none());
        assert_eq!(*block.as_ref()[2].value, 3);
        assert_eq!(block.tail(), [10, 11]);
    });
    assert_eq!(drops.get(), Some(1239));
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn planes_parts() {
    for mode in [None, Some(false), Some(true)] {
        let plan = Four::try_new(3).expect("rows");
        let bytes = plan.layout().size();
        let ((), activity) = Tracker::measure(|| {
            let memory = alloc::raw::Uninit::try_new(plan).expect("four planes");
            let Some(fused) = mode else {
                drop(hint::black_box(memory));
                return;
            };
            let ready = if fused {
                let mut fill = memory.fill::<(plane::Extra, plane::Last)>();
                for _ in 0..3 {
                    let vacant = fill.next().continue_value().expect("pair");
                    let index = vacant.index();
                    fill = vacant.insert((index as u8, index as u16 + 10));
                }
                fill.next().break_value()
            } else {
                let mut fill = memory.fill::<plane::Extra>();
                for _ in 0..3 {
                    let vacant = fill.next().continue_value().expect("extra");
                    let value = vacant.index() as u8;
                    fill = vacant.insert(value);
                }
                let memory = fill.next().break_value().expect("extra complete");
                let mut fill = memory.fill::<plane::Last>();
                for _ in 0..3 {
                    let vacant = fill.next().continue_value().expect("last");
                    let value = vacant.index() as u16 + 10;
                    fill = vacant.insert(value);
                }
                fill.next().break_value()
            };
            let block = ready.expect("both planes complete").finish(());
            assert_eq!(block.extra(), (&[0, 1, 2][..], &[10, 11, 12][..]));
        });
        assert_eq!(activity, [1, bytes, 1, bytes]);
    }
}

#[test]
fn fused_drops_prefix() {
    let drops = cell::Cell::new(Some(0));
    let plan = Split::<Owner<'_>, u64, Owner<'_>>::try_split(3, 2).expect("representable layout");
    let bytes = plan.layout().size() + 4 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let mut fill = alloc::raw::Uninit::try_new(plan)
            .expect("three-plane owner")
            .fill::<(plane::Root, plane::Extra)>();
        for index in 0..2 {
            let vacant = fill.next().continue_value().expect("pair");
            assert_eq!(vacant.index(), index);
            fill = vacant.insert((
                Owner::new(&drops, 2 * index + 1),
                Owner::new(&drops, 2 * index + 2),
            ));
        }
        assert_eq!(fill.next().continue_value().expect("unfinished").index(), 2);
    });
    assert_eq!(drops.get(), Some(1324));
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn drops_root_extra_tail() {
    let drops = cell::Cell::new(Some(0));
    let plan = Split::<Owner<'_>, Owner<'_>, Owner<'_>>::try_split(2, 1).expect("three planes");
    let bytes = plan.layout().size() + 5 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let mut rows = alloc::raw::Uninit::try_new(plan)
            .expect("three-plane owner")
            .fill::<(plane::Root, plane::Extra)>();
        for (root, extra) in [(1, 2), (3, 4)] {
            let vacant = rows.next().continue_value().expect("row");
            rows = vacant.insert((Owner::new(&drops, root), Owner::new(&drops, extra)));
        }
        let stage = rows.next().break_value().expect("rows complete");
        let mut tail = stage.fill::<plane::Tail>();
        let vacant = tail.next().continue_value().expect("tail");
        tail = vacant.insert(Owner::new(&drops, 5));
        drop(tail.next().break_value().expect("tail complete"));
    });
    assert_eq!(drops.get(), Some(52413));
    assert_eq!(activity, [6, bytes, 6, bytes]);
}

#[test]
fn row_bounds_match_layout() {
    fn check<R, T, E, L>() -> usize {
        fn layout<R, T, E, L>(count: usize) -> Result<Layout, LayoutError> {
            let root = Layout::array::<R>(count)?;
            let (layout, _) = root.extend(Layout::array::<T>(count)?)?;
            let (layout, _) = layout.extend(Layout::array::<E>(count)?)?;
            let (layout, _) = layout.extend(Layout::array::<L>(count)?)?;
            Ok(layout.pad_to_align())
        }

        let maximum = <alloc::raw::Columns<R, T, E, L, usize> as alloc::raw::Rows>::EXTRA_MAX;
        assert!(layout::<R, T, E, L>(maximum).is_ok());
        if let Some(overflow) = maximum.checked_add(1) {
            assert!(layout::<R, T, E, L>(overflow).is_err());
        }
        maximum
    }

    check::<u32, u64, u8, u16>();
    check::<u8, Aligned, u16, AlignedZst>();
    check::<Aligned, u8, AlignedZst, u16>();
    check::<u8, u16, Aligned, AlignedZst>();
    check::<u8, u16, AlignedZst, Aligned>();
    check::<(), (), (), ()>();
    assert_eq!(
        check::<AlignedZst, (), AlignedZst, AlignedZst>(),
        usize::MAX
    );
}

#[test]
fn column_extents() {
    fn check<E: alloc::raw::Shape>(plan: E, layout: Layout, tails: usize) {
        assert_eq!((plan.len(), plan.tail_len()), (1, tails));
        assert_eq!(plan.layout(), layout);
        let ((), activity) = Tracker::measure(|| {
            let mut memory = alloc::raw::Uninit::try_new(plan).expect("columns");
            let (a, b, c, d) = memory.planes_mut();
            assert_eq!([a.len(), b.len(), c.len(), d.len()], [1, tails, 1, 1]);
        });
        assert_eq!(activity, [1, layout.size(), 1, layout.size()]);
    }

    type Equal = alloc::raw::Columns<u8, (), (), Aligned, usize>;
    let limit = <Equal as alloc::raw::Rows>::EXTRA_MAX;
    assert!(Equal::try_new(limit).is_ok());
    assert!(matches!(Equal::try_new(limit + 1), Err(alloc::Overflow)));
    let plan = Equal::try_new(1).expect("aligned last");
    let (layout, last) = Layout::new::<u8>()
        .extend(Layout::new::<Aligned>())
        .expect("last plane");
    assert_eq!(plan.last(), last);
    check(plan, layout.pad_to_align(), 1);

    type Root = [u64; 4];
    type Task = [u32; 3];
    for (count, bytes, padded) in [(0, 32, 32), (1, 44, 48), (3, 68, 72)] {
        let plan =
            alloc::raw::Columns::<Root, Task, _, _, _, _>::pair(num::NonZero::<u32>::MIN, count);
        let count = count as usize;
        let (layout, offset) = Layout::new::<Root>()
            .extend(Layout::array::<Task>(count).expect("tasks"))
            .expect("task plane");
        assert_eq!(plan.offset(), offset);
        assert_eq!(layout.size(), bytes);
        assert_eq!(layout.pad_to_align().size(), padded);
        check(plan, layout, count);
    }
}

#[test]
fn split_columns() -> Result<(), LayoutError> {
    type Link = Option<num::NonZero<u64>>;
    type Free = mem::MaybeUninit<u32>;
    for (rows, buckets) in [(0, 0), (0, 3), (2, 0), (3, 8)] {
        let plan = Split::<u16, Link, Free>::try_split(rows, buckets).expect("split columns");
        let (rows, buckets) = (rows as usize, buckets as usize);
        let (layout, tail) = Layout::array::<u16>(rows)?.extend(Layout::array::<Link>(buckets)?)?;
        let (layout, extra) = layout.extend(Layout::array::<Free>(rows)?)?;
        let layout = layout.pad_to_align();
        assert_eq!(plan.layout(), layout);
        let ((), activity) = Tracker::measure(|| {
            let mut block = alloc::raw::Uninit::try_new(plan)
                .expect("one block")
                .fill::<plane::Extra>()
                .blank()
                .fill::<plane::Tail>()
                .blank()
                .finish(0);
            let (state, pairs, links, free) = block.split_mut();
            assert_eq!(
                [pairs.len(), links.len(), free.len()],
                [rows, buckets, rows]
            );
            let base = pairs.as_ptr().addr();
            assert_eq!(links.as_ptr().addr(), base + tail);
            assert_eq!(free.as_ptr().addr(), base + extra);
            if rows != 0 && buckets != 0 {
                let link = &mut links[buckets - 1];
                assert_eq!(*link, None);
                let pair = pairs[0].write(7);
                let slot = free[0].write(3);
                *link = num::NonZero::new(1);
                *state = 2;
                assert_eq!(
                    (*state, *pair, *slot, link.expect("linked").get()),
                    (2, 7, 3, 1)
                );
            }
        });
        let bytes = layout.size();
        let count = usize::from(bytes != 0);
        assert_eq!(activity, [count, bytes, count, bytes]);
    }
    Ok(())
}

#[test]
fn planes_own_extra() {
    let drops = cell::Cell::new(Some(0));
    let owner = Rc::new(());
    let weak = Rc::downgrade(&owner);
    let plan = Split::<Owner<'_>, u64, Aligned>::try_split(3, 2)
        .expect("representable three-plane layout");
    let bytes = plan.layout().size() + 3 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let memory = alloc::raw::Uninit::try_new(plan).expect("three planes");
        let memory = Rows::roots(memory, &drops, &owner).expect("three roots");
        let mut fill = memory.fill::<plane::Extra>();
        for _ in 0..3 {
            let vacant = fill.next().continue_value().expect("extra");
            let value = Aligned(vacant.index() as u8 + 20);
            fill = vacant.insert(value);
        }
        let memory = fill.next().break_value().expect("extra complete");
        let mut fill = memory.fill::<plane::Tail>();
        for value in [10, 11] {
            let vacant = fill.next().continue_value().expect("tail");
            assert!(weak.upgrade().is_some());
            assert_eq!(vacant.index() as u64 + 10, value);
            fill = vacant.insert(value);
        }
        let mut block = fill.next().break_value().expect("tail complete").finish(());
        drop(owner);
        assert!(weak.upgrade().is_none());
        assert_eq!(*block.as_ref()[2].value, 3);
        assert_eq!(block.tail(), [10, 11]);
        assert_eq!(block.values().len(), 3);
        assert!(block.values().iter().map(|value| value.0).eq([20, 21, 22]));
        assert!(block.values().as_ptr().is_aligned());
        block.parts_mut().2[1] = 29;
        assert_eq!(block.tail(), [10, 29]);
        assert_eq!(block.values()[1].0, 21);
    });
    assert_eq!(drops.get(), Some(123));
    assert_eq!(activity, [4, bytes, 4, bytes]);
}

#[test]
fn planes_extra_failure() {
    let plan = Split::<u8, u64, Aligned>::try_split(3, 2).expect("three planes");
    let result =
        Tracker::assert_idle(|| Tracker::fail_after(0, || alloc::raw::Uninit::try_new(plan)));
    assert!(matches!(result, Err(alloc::Exhausted)));
}

#[test]
fn planes_extra_empty() {
    let plan = Split::<u8, u64, Aligned>::try_split(0, 2).expect("empty roots");
    let mut fill = alloc::raw::Uninit::try_new(plan)
        .expect("tail-only allocation")
        .fill::<plane::Root>()
        .next()
        .break_value()
        .expect("empty root")
        .fill::<plane::Extra>()
        .next()
        .break_value()
        .expect("empty extra")
        .fill::<plane::Tail>();
    for _ in 0..2 {
        let vacant = fill.next().continue_value().expect("tail");
        let value = vacant.index() as u64;
        fill = vacant.insert(value);
    }
    let block = fill.next().break_value().expect("tail complete").finish(());
    assert!(block.as_ref().is_empty());
    assert!(block.values().is_empty());
    assert_eq!(block.tail(), [0, 1]);
}

#[test]
fn planes_zero_size() {
    Tracker::assert_idle(|| {
        Tracker::fail_after(0, || {
            let plan = Split::<u64, u64>::try_split(0, 0).expect("empty");
            let block = alloc::raw::Uninit::try_new(plan)
                .expect("empty planes")
                .fill::<plane::Root>()
                .next()
                .break_value()
                .expect("empty root")
                .fill::<plane::Tail>()
                .next()
                .break_value()
                .expect("empty tail")
                .finish(());
            assert!(block.as_ref().is_empty());
            assert!(block.tail().is_empty());
            let plan = Split::<(), ()>::try_split(3, 2).expect("unit planes");
            let block = alloc::raw::Uninit::try_new(plan)
                .expect("zero-sized planes")
                .fill::<plane::Root>()
                .blank()
                .fill::<plane::Tail>()
                .blank()
                .finish(());
            assert_eq!(block.as_ref().len(), 3);
            assert_eq!(block.tail().len(), 2);
        });
    });
}

#[test]
fn block_recovery() {
    type Block = array::raw::Block<mem::MaybeUninit<u64>, usize, Rc<()>>;

    let state = Rc::new(());
    let failed =
        Tracker::assert_idle(|| Tracker::fail_after(0, || Block::try_new(7, state.clone())));
    assert_eq!(failed.err(), Some(alloc::Error::Exhausted));
    assert_eq!(Rc::strong_count(&state), 1);
    let overflow = Tracker::assert_idle(|| Block::try_new(usize::MAX, state.clone()));
    assert_eq!(overflow.err(), Some(alloc::Error::Overflow));
    assert_eq!(Rc::strong_count(&state), 1);
}

#[test]
fn plan_reuse() {
    let len = hint::black_box(num::NonZero::<u32>::MIN.saturating_add(6));
    let plan = Tracker::assert_idle(|| Tracker::fail_after(0, || Plan::<u64, _>::try_new(len)));
    let plan = plan.expect("representable layout needs no allocation");
    let mut first = plan.try_allocate(()).expect("first allocation");
    assert_eq!(*first.extent(), len);
    assert_eq!(size_of_val(&first), 2 * size_of::<usize>());
    first[6].write(29);
    let failed = Tracker::assert_idle(|| Tracker::fail_after(0, || plan.try_allocate(())));
    assert!(matches!(failed, Err(alloc::Exhausted)));
    let second = plan.try_allocate(()).expect("retry preserves the plan");
    assert_eq!(second.len(), first.len());
    assert_ne!(second.as_ptr(), first.as_ptr());
    assert_eq!(unsafe { first[6].assume_init() }, 29);
}

#[test]
fn plan_limits() {
    let limit = isize::MAX as usize / size_of::<u64>();
    Tracker::assert_idle(|| {
        assert!(Plan::<u64, _>::try_new(limit).is_ok());
        for len in [limit + 1, usize::MAX] {
            assert!(matches!(Plan::<u64, _>::try_new(len), Err(alloc::Overflow)));
        }
    });
}

#[test]
fn wrapped_migration() -> Result<(), alloc::Error> {
    let released = {
        let mut owner = Wrapped {
            block: array::raw::Block::try_new(5, (3, 0))?,
        };
        for (index, value) in [(3, 10), (4, 20), (0, 30), (1, 40)] {
            owner.block[index].write(alloc::Global.try_box(value)?);
            owner.block.state_mut().1 += 1;
        }
        let spare = array::raw::Block::try_new(8, ()).expect("replacement allocation");
        let (state, trace) = Tracker::activity(|| {
            // SAFETY: the two runs transfer all four initialized values from
            // the five-slot owner into disjoint slots of the empty eight-slot spare.
            unsafe {
                owner.block.relocate(spare, [(3, 0, 2), (0, 2, 2)]);
            }
            let state = *owner.block.state();
            *owner.block.state_mut() = (0, 4);
            state
        });
        assert_eq!(state, (3, 4));
        assert_eq!(trace.allocations, 0);
        assert_eq!(trace.deallocations, 1);
        assert_eq!(owner.block.len(), 8);
        let (head, _) = *owner.block.state();
        let values: [u64; 4] = from_fn(|index| {
            let slot = &owner.block[(head + index) % owner.block.len()];
            // SAFETY: the owner retains this initialized logical prefix.
            **unsafe { slot.assume_init_ref() }
        });
        assert_eq!(values, [10, 20, 30, 40]);
        Tracker::begin()
    };
    let trace = released.finish();
    assert_eq!(trace.allocations, 0);
    assert_eq!(trace.deallocations, 5);
    Ok(())
}
