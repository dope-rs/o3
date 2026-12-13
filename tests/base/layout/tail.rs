use crate::common;

use std::{alloc::Layout, cell::Cell, num::NonZero, ptr};

use common::alloc::{AlignedZst, Header, tail::Tail};
use o3::{
    alloc::{self, tail},
    depot::{self, index::Initialized},
    mem,
};

#[test]
fn repeats_copy() -> Result<(), alloc::Exhausted> {
    let block = tail::Plan::<Header, u16>::fixed::<3>()
        .try_allocate()?
        .repeat(Header(5), 9);
    let view = tail::raw::View::new(&block);
    assert_eq!(view.header().0, 5);
    assert_eq!(view.as_slice(), &[9, 9, 9]);
    Ok(())
}

#[test]
fn retains_prefix() -> Result<(), alloc::Exhausted> {
    let mut block = tail::Plan::<Header, u16>::fixed::<3>()
        .try_allocate()?
        .repeat(Header(5), 9);
    *block.as_mut_slice().first_mut().expect("first") = 7;
    let view = tail::raw::View::new(&block);
    let count = NonZero::<u32>::MIN.saturating_add(1);
    assert!(tail::raw::Portion::try_new(view, count.saturating_add(2)).is_none());
    let full = tail::raw::Portion::try_new(view, count.saturating_add(1)).expect("exact");
    assert_eq!(full.as_slice(), &[7, 9, 9]);
    let part = tail::raw::Portion::try_new(view, count).expect("shorter");
    assert_eq!(std::mem::size_of_val(&part), 2 * size_of::<usize>());
    assert!(ptr::eq(part.header(), view.header()));
    assert_eq!(part.count(), count);
    assert_eq!(part.as_slice(), &[7, 9]);
    let retired = Cell::new(0);
    let lease = mem::Lease::new(Tail(&retired), part);
    let slot = unsafe { depot::raw::Proof::<_, Initialized<()>>::initialized((&lease, 1_usize)) };
    let (owner, entry) = slot.portion();
    assert!(ptr::eq(owner, &lease));
    drop(lease);
    assert_eq!(retired.get(), 2);
    assert!(ptr::eq(entry, &view.as_slice()[1]));
    Ok(())
}

#[test]
fn initializes_header() {
    let headers = Cell::new(Some(0));
    let entries = Cell::new(Some(0));
    let mut block = tail::Plan::<common::Counted<_>, common::Counted<_>>::fixed::<2>()
        .try_allocate()
        .expect("header and uninitialized tail")
        .init(common::Counted(&headers));
    assert_eq!(tail::raw::View::new(&block).header().0.get(), Some(0));
    block.as_mut_slice()[0].write(common::Counted(&entries));
    drop(block);
    assert_eq!(headers.get(), Some(1));
    assert_eq!(entries.get(), Some(0));
}

#[test]
fn bounds_match_layout() {
    compare::<(), ()>();
    compare::<(), u8>();
    compare::<u8, u16>();
    compare::<u64, Header>();
    compare::<Header, u8>();
    compare::<Header, u16>();
    compare::<Header, Header>();
    compare::<AlignedZst, u16>();
    compare::<u8, AlignedZst>();
    compare::<AlignedZst, AlignedZst>();
    assert_eq!(
        tail::Plan::<(), ()>::fixed::<{ usize::MAX }>().size(),
        std::mem::size_of::<usize>()
    );
}

fn compare<H, T>() {
    let maximum = isize::MAX as usize;
    let (prefix, _) = Layout::new::<H>()
        .extend(Layout::new::<usize>())
        .expect("header");
    let prefix = prefix.pad_to_align();
    for len in [
        0,
        1,
        2,
        3,
        7,
        8,
        63,
        64,
        65,
        maximum / 64 - 3,
        maximum / 64,
        maximum / 2 - 3,
        maximum / 2,
        maximum - 8,
        maximum,
        usize::MAX,
    ] {
        let expected = Layout::array::<T>(len)
            .and_then(|tail| prefix.extend(tail))
            .map(|(layout, _)| layout.pad_to_align().size())
            .map_err(|_| alloc::Overflow);
        assert_eq!(
            tail::Plan::<H, T>::try_new(len).map(tail::Plan::size),
            expected,
            "length {len}"
        );
    }
}
