pub mod common;

use std::{cell::Cell, hint, mem, ops::ControlFlow, ptr};

use common::alloc::{
    system::Tracker,
    tail::{Entry, Header},
};
use o3::alloc::{self, tail};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn initializes_exact_tail() {
    for count in hint::black_box([0, 3]) {
        let drops = Cell::new(Some(0));
        let observed = Cell::new(None);
        let plan = tail::Plan::<Header<'_>, Entry<'_>>::try_new(count).expect("tail layout");
        let bytes = (count + 1) * mem::size_of::<Entry<'_>>();
        let freed = {
            let (memory, cold) = Tracker::measure(|| plan.try_allocate());
            assert_eq!(cold, [1, bytes, 0, 0]);
            let memory = memory.expect("header and exact tail allocation");
            let block = Tracker::assert_idle(|| {
                let mut fill = memory.fill(Header {
                    drops: &drops,
                    observed: &observed,
                });
                loop {
                    fill = match fill.next() {
                        ControlFlow::Continue(vacant) => {
                            let entry = Entry::new(vacant.ordinal());
                            vacant.insert(entry)
                        }
                        ControlFlow::Break(block) => return block,
                    };
                }
            });
            let values = tail::raw::View::new(&block).as_slice();
            assert_eq!(values.len(), count);
            assert_eq!(values.as_ptr().addr() % 128, 0);
            for (index, slot) in values.iter().enumerate() {
                slot.drops.set(Some(&drops));
                assert_eq!(slot.index, index);
            }
            Tracker::begin()
        };
        freed.assert_freed(1, bytes);
        assert_eq!(drops.get(), Some(count + 1));
        assert_eq!(observed.get(), Some(Some(count)));
    }
}

#[test]
fn failure_is_inert() {
    let plan = tail::Plan::<Header<'_>, Entry<'_>>::fixed::<3>();
    let (memory, activity) = Tracker::activity(|| Tracker::fail_after(0, || plan.try_allocate()));
    assert!(matches!(memory, Err(alloc::Exhausted)));
    activity.assert_idle();
}

#[test]
fn recovers_aligned_owner() {
    use std::num::NonZero;

    let drops = Cell::new(Some(0));
    let observed = Cell::new(None);
    {
        let count = NonZero::new(3u32).expect("nonzero tail");
        let mut fill = tail::Plan::<Header<'_>, Entry<'_>, _>::try_new(count)
            .expect("aligned layout")
            .try_allocate()
            .expect("tail allocation")
            .fill(Header {
                drops: &drops,
                observed: &observed,
            });
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let entry = Entry::new(vacant.ordinal() as usize);
                    vacant.insert(entry)
                }
                ControlFlow::Break(block) => break block,
            };
        };
        for index in 0..count.get() {
            // SAFETY: the loop visits each exact initialized resident once.
            let resident = unsafe { tail::raw::Resident::new(tail::raw::View::new(&block), index) };
            let entry = resident.get();
            entry.drops.set(Some(&drops));
            entry.value.set(index as usize + 7);
            // SAFETY: each entry stores its immutable original construction ordinal.
            let view = unsafe { resident.view(entry.index as u32) };
            assert!(std::ptr::eq(
                view.header(),
                tail::raw::View::new(&block).header()
            ));
            assert!(std::ptr::eq(
                view.as_slice(),
                tail::raw::View::new(&block).as_slice()
            ));
            assert_eq!(
                view.as_slice()[index as usize].value.get(),
                index as usize + 7
            );
        }
    }
    assert_eq!(drops.get(), Some(4));
    assert_eq!(observed.get(), Some(Some(3)));
}

#[test]
fn preserves_header_address() {
    let memory = tail::Plan::<u64, ptr::NonNull<u64>>::fixed::<3>()
        .try_allocate()
        .expect("header with three resident pointers");
    let mut fill = memory.fill(23);
    let block = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let header = ptr::NonNull::from(vacant.header());
                vacant.insert(header)
            }
            ControlFlow::Break(block) => break block,
        };
    };
    for pointer in tail::raw::View::new(&block).as_slice() {
        assert_eq!(
            *pointer,
            ptr::NonNull::from(tail::raw::View::new(&block).header())
        );
    }
}

#[test]
fn initializes_zero_sizes() {
    for count in [0, 17] {
        let memory = tail::Plan::<u8, ()>::try_new(count)
            .expect("zero-sized layout")
            .try_allocate()
            .expect("header allocation");
        let mut written = 0;
        let mut fill = memory.fill(4);
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    assert_eq!(vacant.ordinal(), written);
                    written += 1;
                    vacant.insert(())
                }
                ControlFlow::Break(block) => break block,
            };
        };
        assert_eq!(written, count);
        assert_eq!(tail::raw::View::new(&block).as_slice().len(), count);
    }
}
