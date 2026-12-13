pub mod common;

use std::{cell::Cell, mem, num::NonZero, ops::ControlFlow};

use common::{
    alloc::system::Tracker,
    depot::{
        index::{Bitmap, Borrowed},
        model::Lcg,
    },
};
use o3::depot::{
    Bounds,
    capacity::{Count, Limit},
    index::bitmap::{self, Access as _},
    raw::Proof,
};

// SAFETY: construction lends an exact zeroed plane within its declared depth;
// only bitmap row operations mutate the borrowed words.

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

const LARGE: usize = 262145;

#[test]
fn borrows_exact_planes() {
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    for capacity in [0, 1, 64, 65, 4096, 4097, LARGE as u32] {
        let shape = bitmap::Shape::<u32>::new(capacity);
        let cells = vec![Cell::new(0); shape.words()];
        let source = unsafe { Borrowed::new(shape, &cells) };
        let end = shape.bits();
        let rows = end - cases.limit(end)..end;
        Tracker::assert_idle(|| {
            for index in rows.clone() {
                let row = bitmap::raw::Row::try_new(&source, index).expect("bounded row");
                assert!(!row.contains(()));
                row.update::<true>(());
                assert!(row.contains(()));
            }
            for index in rows {
                let row = (&source).find((), 0).expect("remaining row");
                assert_eq!(row.index(), index);
                row.update::<false>(());
            }
            assert!((&source).find((), 0).is_none());
            assert!(source.is_empty(()));
        });
        assert!(cells.iter().all(|word| word.get() == 0));
    }
}

#[test]
fn sizes_boundary_levels() {
    for shape in Bitmap::<u32>::levels() {
        let mut owner = Bitmap::try_new(shape, bitmap::Fill::Full).expect("plane");
        assert_eq!(owner.check_full(), Ok(()));
    }
}

#[test]
fn traverses_summaries() {
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    for bits in [63, 255, 4095, cases.limit(LARGE) as u32] {
        let shape = bitmap::Shape::<u32>::new(bits);
        let mut owner = Bitmap::try_new(shape, bitmap::Fill::Full).expect("plane");
        assert_eq!(owner.check_full(), Ok(()));
    }
}

#[test]
fn sizes_paired_planes() {
    let packed = usize::BITS / 2;
    let level = packed * usize::BITS;
    for entries in [1, packed, packed + 1, level, level + 1, u32::MAX] {
        let pair = bitmap::Pair::new(NonZero::new(entries).expect("entries"));
        let base = bitmap::Shape::<u32>::new(entries.div_ceil(packed));
        assert_eq!(pair.shape().bits(), base.bits());
        assert_eq!(
            o3::alloc::raw::Extent::len(&pair),
            base.bits() + 2 * base.words()
        );
    }
}

#[test]
fn rejects_first_admission() {
    for capacity in [0, 1, 64, 65, 4097] {
        let owner = Bitmap::try_new(bitmap::Shape::<u32>::new(capacity), bitmap::Fill::Empty)
            .expect("bitmap storage allocates");
        let capacity = capacity as usize;
        for index in [capacity, usize::MAX] {
            let result = bitmap::raw::Row::try_new(&owner, index);
            assert_eq!(result.err(), Some(Bounds { index, capacity }));
        }
    }
}

#[test]
fn consumes_occupancy() {
    let mut owner = Bitmap::try_new(bitmap::Shape::<u32>::new(4097), bitmap::Fill::Empty)
        .expect("bitmap storage allocates");
    let row = bitmap::raw::Row::try_new(&owner, 4096).expect("row");
    row.update::<true>(());
    row.update::<true>(());
    Tracker::assert_idle(|| {
        let removed = (&mut owner).pop_from((), 4096).expect("occupied row");
        assert_eq!(removed.index(), 4096);
    });
    assert!(owner.is_empty(()));
    let row = bitmap::raw::Row::try_new(&owner, 4096).expect("row");
    row.update::<false>(());
    row.update::<false>(());
    assert!((&owner).find((), 0).is_none());
}

#[test]
fn retains_nonempty_domain() {
    for capacity in [1, 65, 4097] {
        let capacity = NonZero::new(capacity).expect("positive");
        let shape = bitmap::Shape::<NonZero<u32>>::new(capacity);
        let owner = Bitmap::try_new(shape, bitmap::Fill::Empty).expect("plane");
        Tracker::assert_idle(|| {
            let entry = bitmap::raw::Row::clamp(&owner, usize::MAX);
            assert_eq!(entry.index(), capacity.get() as usize - 1);
            let position = entry.position();
            entry.update::<true>(());
            let removed = (&owner).pop_from((), 0).expect("last row");
            assert_eq!(removed.index(), entry.index());
            // SAFETY: the retained position came from this owner's unchanged domain;
            // membership changed, but the physical row remained initialized.
            let source = unsafe { Proof::physical(&owner, position) };
            let entry = bitmap::raw::Row::from_source(source);
            assert!(!entry.contains(()));
            entry.update::<true>(());
            entry.update::<false>(());
        });
    }
}

#[test]
fn preserves_summaries() {
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    let large = cases.limit(LARGE) as u32;
    let steps = cases.limit(4096);
    for capacity in [1, 63, 64, 65, 255, 4095, 4096, 4097, large] {
        let mut owner = Bitmap::try_new(bitmap::Shape::<u32>::new(capacity), bitmap::Fill::Empty)
            .expect("bitmap storage allocates");
        let mut model = vec![false; capacity as usize];
        let mut rng = Lcg::<1>::new(0xc37a_0b15_91d4_ee6du64);
        Tracker::assert_idle(|| {
            for step in 0..steps {
                let seed = rng.advance();
                let index = (seed >> 32) as usize % model.len();
                let row = bitmap::raw::Row::try_new(&owner, index).expect("bounded row");
                model[index] = step % 3 != 0;
                if model[index] {
                    row.update::<true>(());
                } else {
                    row.update::<false>(());
                }
                assert_eq!(row.contains(()), model[index]);
                let start = if step % 7 == 0 {
                    usize::MAX
                } else {
                    seed as usize % model.len()
                };
                let expected = model.iter().enumerate().skip(start).find(|(_, set)| **set);
                assert_eq!(
                    (&owner).find((), start).map(|row| row.index()),
                    expected.map(|(index, _)| index)
                );
                if step % 4 == 0 {
                    let offset = start % model.len();
                    let expected = (offset..model.len())
                        .chain(0..offset)
                        .find(|index| model[*index]);
                    let removed = (&mut owner).pop_from((), start);
                    assert_eq!(removed.as_ref().map(|row| row.index()), expected);
                    if let Some(index) = expected {
                        model[index] = false;
                    }
                }
                assert_eq!(owner.is_empty(()), !model.iter().any(|set| *set));
            }
        });
    }
}

#[test]
fn preserves_count_domain() {
    use o3::alloc::{array, tail};

    for out in [0, 65537] {
        assert!(Limit::<65536>::new(out).is_none());
    }
    assert_eq!(Count::EMPTY.raw(), 0);
    assert_eq!(Count::MAX.raw(), u32::MAX);
    assert_eq!(Count::new(17).raw(), 17);
    let max = Count::try_from(u32::MAX as usize).expect("the u32 maximum must fit capacity");
    assert!(max == Count::MAX);
    for raw in [1, u32::MAX] {
        let count = NonZero::new(raw as usize).expect("nonzero");
        assert_eq!(Count::try_nonzero(count).expect("representable").get(), raw);
    }
    let floor = NonZero::new(64).expect("floor");
    for (current, required, limit, target) in [
        (1, 1, 9, 0),
        (1, 10, 9, 0),
        (0, 1, 7, 7),
        (0, 1, 128, 64),
        (64, 65, 255, 128),
        (64, 65, 100, 100),
        (0, max.get(), max.get(), u32::MAX),
    ] {
        assert_eq!(
            Count::geometric(current, required, limit, floor),
            NonZero::new(target)
        );
    }
    if usize::BITS > 32 {
        for needed in [u32::MAX as usize + 1, usize::MAX] {
            assert!(Count::geometric(0, 1, needed, floor).is_none());
            assert!(matches!(Count::try_from(needed), Err(error) if error.requested() == needed));
            let count = NonZero::new(needed).expect("nonzero");
            assert!(matches!(Count::try_nonzero(count), Err(error) if error.requested() == needed));
        }
    }
    assert_eq!(
        mem::size_of::<tail::Plan<u32, u32, Count>>(),
        mem::size_of::<Count>()
    );
    for len in [0, 3, 17] {
        let count = Count::new(len);
        assert_eq!(o3::alloc::raw::Extent::len(&count), len as usize);
        let mut fill = tail::Plan::<u32, u32, Count>::try_new(count)
            .expect("layout")
            .try_allocate()
            .expect("tail allocation")
            .fill(len);
        let block = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let ordinal = vacant.ordinal();
                    vacant.insert(ordinal)
                }
                ControlFlow::Break(block) => break block,
            };
        };
        assert!(
            tail::raw::View::new(&block)
                .as_slice()
                .iter()
                .copied()
                .eq(0..len)
        );
    }
    Tracker::assert_idle(|| {
        const EMPTY: array::raw::Block<u64, Count> = array::raw::Block::empty(());
        assert!(EMPTY.is_empty());
    });
}
