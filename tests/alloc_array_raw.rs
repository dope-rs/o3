pub mod common;

use std::{array::from_fn, cell, hint, mem, num, ops::ControlFlow, rc::Rc};

use common::alloc::{
    AlignedZst, EmptyRows, Plan, Rows, Wrapped,
    owner::{Aligned, Owner},
    system::Tracker,
};
use o3::alloc::{self, plane, raw::Shape as _};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn releases_unpublished() {
    let bytes = Rows.layout().size();
    let ((), activity) = Tracker::measure(|| {
        hint::black_box(alloc::raw::Uninit::try_new(Rows).expect("representable layout"));
    });
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn planes_own_roots() {
    let drops = cell::Cell::new(Some(0));
    let calls = cell::Cell::new(0);
    let owner = Rc::new(());
    let weak = Rc::downgrade(&owner);
    let plan = Plan::<Owner<'_>, u64>::try_new(3, 2).expect("representable plane layouts");
    let bytes = plan.layout().size() + 4 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let drops = &drops;
        let calls = &calls;
        let mut fill = alloc::raw::Uninit::try_new(plan)
            .expect("two initialized planes")
            .fill::<plane::Root>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    assert_eq!(Rc::strong_count(&owner), 1);
                    calls.set(calls.get() + 1);
                    let value = Box::new(vacant.index() + 1);
                    vacant.insert(Owner { drops, value })
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Tail>();
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    assert!(weak.upgrade().is_some());
                    calls.set(calls.get() + 1);
                    let value = vacant.index() as u64 + 10;
                    vacant.insert(value)
                }
                ControlFlow::Break(memory) => {
                    break memory.finish(Owner {
                        drops,
                        value: Box::new(9),
                    });
                }
            };
        };
        drop(owner);
        assert!(weak.upgrade().is_none());
        assert_eq!(*block.as_ref()[2].value, 3);
        assert_eq!(block.tail(), [10, 11]);
    });
    assert_eq!(calls.get(), 5);
    assert_eq!(drops.get(), Some(1239));
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn planes_parts() {
    let calls = cell::Cell::new(0);
    let bytes = alloc::raw::Shape::layout(&Rows).size();
    let ((), activity) = Tracker::measure(|| {
        let mut fill = alloc::raw::Uninit::try_new(Rows)
            .expect("four-plane allocation")
            .fill::<plane::Extra>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    calls.set(calls.get() + 1);
                    let value = vacant.index() as u8;
                    vacant.insert(value)
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Last>();
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let value = vacant.index() as u16 + 10;
                    vacant.insert(value)
                }
                ControlFlow::Break(memory) => break memory.finish(()),
            };
        };
        assert_eq!(block.extra(), (&[0, 1, 2][..], &[10, 11, 12][..]));
    });
    assert_eq!(calls.get(), 3);
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn planes_fused() {
    let bytes = alloc::raw::Shape::layout(&Rows).size();
    let ((), activity) = Tracker::measure(|| {
        let mut fill = alloc::raw::Uninit::try_new(Rows)
            .expect("four-plane allocation")
            .fill::<(plane::Extra, plane::Last)>();
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = vacant.index();
                    vacant.insert((index as u8, index as u16 + 10))
                }
                ControlFlow::Break(memory) => break memory.finish(()),
            };
        };
        assert_eq!(block.extra(), (&[0, 1, 2][..], &[10, 11, 12][..]));
    });
    assert_eq!(activity, [1, bytes, 1, bytes]);
}

#[test]
fn fused_drops_prefix() {
    let drops = cell::Cell::new(Some(0));
    let plan = Plan::<Owner<'_>, u64, Owner<'_>>::try_new(3, 2).expect("representable layout");
    let bytes = plan.layout().size() + 4 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let drops = &drops;
        let mut fill = alloc::raw::Uninit::try_new(plan)
            .expect("three-plane owner")
            .fill::<(plane::Root, plane::Extra)>();
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) if vacant.index() == 2 => break,
                ControlFlow::Continue(vacant) => {
                    let index = vacant.index();
                    vacant.insert((
                        Owner {
                            drops,
                            value: Box::new(2 * index + 1),
                        },
                        Owner {
                            drops,
                            value: Box::new(2 * index + 2),
                        },
                    ))
                }
                ControlFlow::Break(_) => break,
            };
        }
    });
    assert_eq!(drops.get(), Some(1324));
    assert_eq!(activity, [5, bytes, 5, bytes]);
}

#[test]
fn row_bounds_match_layout() {
    use std::alloc::{Layout, LayoutError};

    fn check<R, T, E, L>() {
        fn layout<R, T, E, L>(count: usize) -> Result<Layout, LayoutError> {
            let root = Layout::array::<R>(count)?;
            let (layout, _) = root.extend(Layout::array::<T>(count)?)?;
            let (layout, _) = layout.extend(Layout::array::<E>(count)?)?;
            let (layout, _) = layout.extend(Layout::array::<L>(count)?)?;
            Ok(layout.pad_to_align())
        }

        let maximum = <EmptyRows<R, T, E, L> as alloc::raw::Rows>::EXTRA_MAX;
        assert!(layout::<R, T, E, L>(maximum).is_ok());
        if let Some(overflow) = maximum.checked_add(1) {
            assert!(layout::<R, T, E, L>(overflow).is_err());
        }
    }

    check::<u32, u64, u8, u16>();
    check::<u8, Aligned, u16, AlignedZst>();
    check::<Aligned, u8, AlignedZst, u16>();
    check::<u8, u16, Aligned, AlignedZst>();
    check::<u8, u16, AlignedZst, Aligned>();
    check::<(), (), (), ()>();
    check::<AlignedZst, (), AlignedZst, AlignedZst>();
    assert_eq!(
        <EmptyRows<AlignedZst, (), AlignedZst, AlignedZst> as alloc::raw::Rows>::EXTRA_MAX,
        usize::MAX
    );
}

#[test]
fn planes_own_extra() {
    let drops = cell::Cell::new(Some(0));
    let calls = cell::Cell::new(0);
    let owner = Rc::new(());
    let weak = Rc::downgrade(&owner);
    let plan =
        Plan::<Owner<'_>, u64, Aligned>::try_new(3, 2).expect("representable three-plane layout");
    let bytes = plan.layout().size() + 3 * mem::size_of::<usize>();
    let ((), activity) = Tracker::measure(|| {
        let drops = &drops;
        let calls = &calls;
        let mut fill = alloc::raw::Uninit::try_new(plan)
            .expect("initialized three-plane owner")
            .fill::<plane::Root>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    assert_eq!(Rc::strong_count(&owner), 1);
                    calls.set(calls.get() + 1);
                    let value = Box::new(vacant.index() + 1);
                    vacant.insert(Owner { drops, value })
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Extra>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let value = Aligned(vacant.index() as u8 + 20);
                    vacant.insert(value)
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Tail>();
        let mut block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    assert!(weak.upgrade().is_some());
                    assert_eq!(calls.get(), 3);
                    let value = vacant.index() as u64 + 10;
                    vacant.insert(value)
                }
                ControlFlow::Break(memory) => break memory.finish(()),
            };
        };
        drop(owner);
        assert!(weak.upgrade().is_none());
        assert_eq!(*block.as_ref()[2].value, 3);
        assert_eq!(block.tail(), [10, 11]);
        assert_eq!(block.values().len(), 3);
        assert_eq!(
            [
                block.values()[0].0,
                block.values()[1].0,
                block.values()[2].0
            ],
            [20, 21, 22]
        );
        assert_eq!(block.values().as_ptr().addr() % align_of::<Aligned>(), 0);
        block.parts_mut().2[1] = 29;
        assert_eq!(block.tail(), [10, 29]);
        assert_eq!(block.values()[1].0, 21);
    });
    assert_eq!(drops.get(), Some(123));
    assert_eq!(activity, [4, bytes, 4, bytes]);
}

#[test]
fn planes_extra_failure() {
    let calls = cell::Cell::new(0);
    let plan = Plan::<u8, u64, Aligned>::try_new(3, 2).expect("representable three-plane layout");
    let (result, activity) = Tracker::activity(|| {
        Tracker::fail_after(0, || {
            let mut fill = alloc::raw::Uninit::try_new(plan)?.fill::<plane::Root>();
            let memory = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => {
                        calls.set(calls.get() + 1);
                        let value = vacant.index() as u8;
                        vacant.insert(value)
                    }
                    ControlFlow::Break(memory) => break memory,
                };
            };
            let mut fill = memory.fill::<plane::Extra>();
            let memory = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => vacant.insert(Aligned(0)),
                    ControlFlow::Break(memory) => break memory,
                };
            };
            let mut fill = memory.fill::<plane::Tail>();
            loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => {
                        calls.set(calls.get() + 1);
                        vacant.insert(0)
                    }
                    ControlFlow::Break(memory) => return Ok(memory.finish(())),
                };
            }
        })
    });
    assert!(matches!(result, Err(alloc::Exhausted)));
    assert_eq!(calls.get(), 0);
    activity.assert_idle();
}

#[test]
fn planes_extra_empty() {
    let plan =
        Plan::<u8, u64, Aligned>::try_new(0, 2).expect("empty root with aligned auxiliary plane");
    let mut fill = alloc::raw::Uninit::try_new(plan)
        .expect("tail-only allocation")
        .fill::<plane::Root>();
    let memory = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => vacant.insert(0),
            ControlFlow::Break(memory) => break memory,
        };
    };
    let mut fill = memory.fill::<plane::Extra>();
    let memory = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => vacant.insert(Aligned(0)),
            ControlFlow::Break(memory) => break memory,
        };
    };
    let mut fill = memory.fill::<plane::Tail>();
    let block = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let value = vacant.index() as u64;
                vacant.insert(value)
            }
            ControlFlow::Break(memory) => break memory.finish(()),
        };
    };
    assert!(block.as_ref().is_empty());
    assert!(block.values().is_empty());
    assert_eq!(block.tail(), [0, 1]);
}

#[test]
fn planes_zero_size() {
    let calls = cell::Cell::new(0);
    let ((), activity) = Tracker::activity(|| {
        Tracker::fail_after(0, || {
            let plan = Plan::<u64, u64>::try_new(0, 0).expect("representable plane layouts");
            let mut fill = alloc::raw::Uninit::try_new(plan)
                .expect("empty planes")
                .fill::<plane::Root>();
            let memory = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => {
                        calls.set(calls.get() + 1);
                        vacant.insert(0)
                    }
                    ControlFlow::Break(memory) => break memory,
                };
            };
            let mut fill = memory.fill::<plane::Tail>();
            let block = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => {
                        calls.set(calls.get() + 1);
                        vacant.insert(0)
                    }
                    ControlFlow::Break(memory) => break memory.finish(()),
                };
            };
            assert!(block.as_ref().is_empty());
            assert!(block.tail().is_empty());
            let plan = Plan::<(), ()>::try_new(3, 2).expect("representable plane layouts");
            let mut fill = alloc::raw::Uninit::try_new(plan)
                .expect("zero-sized planes")
                .fill::<plane::Root>();
            let memory = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => vacant.insert(()),
                    ControlFlow::Break(memory) => break memory,
                };
            };
            let mut fill = memory.fill::<plane::Tail>();
            let block = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => vacant.insert(()),
                    ControlFlow::Break(memory) => break memory.finish(()),
                };
            };
            assert_eq!(block.as_ref().len(), 3);
            assert_eq!(block.tail().len(), 2);
        });
    });
    assert_eq!(calls.get(), 0);
    activity.assert_idle();
}

#[test]
fn block_recovery() {
    use o3::alloc::array;

    let state = Rc::new(());
    let (result, activity) = Tracker::activity(|| {
        Tracker::fail_after(0, || {
            array::raw::Block::<mem::MaybeUninit<u64>, _, _>::try_new(7_usize, state.clone())
        })
    });
    assert!(matches!(result, Err(alloc::Error::Exhausted)));
    assert_eq!(Rc::strong_count(&state), 1);
    activity.assert_idle();
    let (overflow, activity) = Tracker::activity(|| {
        array::raw::Block::<mem::MaybeUninit<u64>, _, _>::try_new(usize::MAX, state.clone())
    });
    assert!(matches!(overflow, Err(alloc::Error::Overflow)));
    assert_eq!(Rc::strong_count(&state), 1);
    activity.assert_idle();
}

#[test]
fn plan_reuse() {
    use o3::alloc::array::Plan;

    let len = hint::black_box(num::NonZero::<u32>::MIN.saturating_add(6));
    let (plan, activity) =
        Tracker::activity(|| Tracker::fail_after(0, || Plan::<u64, _>::try_new(len)));
    let plan = plan.expect("representable layout needs no allocation");
    activity.assert_idle();
    let mut first = plan.try_allocate(()).expect("first allocation");
    assert_eq!(*first.extent(), len);
    assert_eq!(size_of_val(&first), 2 * size_of::<usize>());
    first[6].write(29);
    let (failed, activity) = Tracker::activity(|| Tracker::fail_after(0, || plan.try_allocate(())));
    assert!(matches!(failed, Err(alloc::Exhausted)));
    activity.assert_idle();
    let second = plan.try_allocate(()).expect("retry preserves the plan");
    assert_eq!(second.len(), first.len());
    assert_ne!(second.as_ptr(), first.as_ptr());
    assert_eq!(unsafe { first[6].assume_init() }, 29);
}

#[test]
fn plan_limits() {
    use o3::alloc::array::Plan;

    let limit = isize::MAX as usize / size_of::<u64>();
    Tracker::assert_idle(|| {
        assert!(Plan::<u64, _>::try_new(limit).is_ok());
        assert!(matches!(
            Plan::<u64, _>::try_new(limit + 1),
            Err(alloc::Overflow)
        ));
        assert!(matches!(
            Plan::<u64, _>::try_new(usize::MAX),
            Err(alloc::Overflow)
        ));
    });
}

#[test]
fn wrapped_migration() -> Result<(), alloc::Error> {
    use alloc::array;

    let released = {
        let mut owner = Wrapped {
            block: array::raw::Block::try_new(5, (3, 0))?,
        };
        for (index, value) in [(3, 10), (4, 20), (0, 30), (1, 40)] {
            owner.block[index].write(alloc::BoxExt::try_new(value)?);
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
