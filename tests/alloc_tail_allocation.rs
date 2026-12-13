pub mod common;

use std::{cell::Cell, hint, mem, num::NonZero, ops::ControlFlow, ptr};

use common::alloc::{
    system::Tracker,
    tail::{Entry, Header},
};
use o3::alloc::{self, tail};
use o3::base::num::raw::{Width, Word};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn initializes_exact_tail() {
    for count in hint::black_box([0_usize, 3]) {
        aligned(count);
    }
}

fn aligned<N: alloc::raw::TailExtent>(extent: N) {
    let count = extent.len();
    let drops = Cell::new(Some(0));
    let observed = Cell::new(None);
    let plan = tail::Plan::<Header<'_>, Entry<'_>, N>::try_new(extent).expect("tail layout");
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
                        let entry = Entry::new(vacant.ordinal().offset());
                        vacant.insert(entry)
                    }
                    ControlFlow::Break(block) => return block,
                };
            }
        });
        let view = tail::raw::View::new(&block);
        let values = view.as_slice();
        assert_eq!(values.len(), count);
        assert_eq!(values.as_ptr().addr() % 128, 0);
        for (index, slot) in values.iter().enumerate() {
            assert_eq!(slot.index, index);
            let resident = unsafe { tail::raw::Resident::new(view, N::Index::from_usize(index)) };
            let entry = resident.get();
            assert!(ptr::eq(entry, slot));
            entry.drops.set(Some(&drops));
            entry.value.set(index + 7);
            let owner = unsafe { resident.view(N::Index::from_usize(entry.index)) };
            assert!(ptr::eq(owner.header(), view.header()));
            assert!(ptr::eq(owner.as_slice(), values));
            assert_eq!(owner.as_slice()[index].value.get(), index + 7);
        }
        Tracker::begin()
    };
    freed.assert_freed(1, bytes);
    assert_eq!(drops.get(), Some(count + 1));
    assert_eq!(observed.get(), Some(Some(count)));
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
    aligned(NonZero::new(3u32).expect("nonzero tail"));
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
    let view = tail::raw::View::new(&block);
    let header = ptr::NonNull::from(view.header());
    for pointer in view.as_slice() {
        assert_eq!(*pointer, header);
    }
}

#[test]
fn initializes_zero_sizes() {
    for count in [0, 17] {
        let memory = tail::Plan::<u8, ()>::try_new(count)
            .expect("zero-sized layout")
            .try_allocate()
            .expect("header allocation");
        let mut fill = memory.fill(4);
        for index in 0..count {
            let vacant = fill.next().continue_value().expect("vacant");
            assert_eq!(vacant.ordinal(), index);
            fill = vacant.insert(());
        }
        let block = fill.next().break_value().expect("complete");
        assert_eq!(tail::raw::View::new(&block).as_slice().len(), count);
    }
}
