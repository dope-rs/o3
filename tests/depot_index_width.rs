pub mod common;

use std::{collections::BTreeSet, num::NonZero};

use common::{alloc::system::Tracker, depot::index::Bitmap};
use o3::depot::index::bitmap::{self, Access as _};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn initializes_width() {
    let byte = bitmap::Shape::<u32, u32>::new(256);
    assert_eq!(byte.words(), 9);
    assert_eq!(
        size_of::<bitmap::Shape<u32, u32>>(),
        size_of::<bitmap::Shape>()
    );
    for shape in Bitmap::<u32, u32>::levels().into_iter().chain([byte]) {
        let mut owner = Bitmap::try_new(shape, bitmap::Fill::Full).expect("plane");
        assert_eq!(owner.check_full(), Ok(()));
    }
}

#[test]
fn retains_membership() {
    let mut compact = Bitmap::try_new(
        bitmap::Shape::<NonZero<u32>, u32>::new(NonZero::new(255).expect("bits")),
        bitmap::Fill::Empty,
    )
    .expect("compact fixture");
    let mut model = BTreeSet::new();
    let mut cursor = 0u8;
    for step in 0usize..4096 {
        let index = step.wrapping_mul(73).wrapping_add(step / 7) % 255;
        let row = bitmap::raw::Row::try_new(&compact, index).expect("compact row");
        if step % 3 != 0 {
            row.update::<true>(());
            model.insert(index);
        } else {
            let start = usize::from(cursor);
            let expected = model
                .range(start % 255..)
                .next()
                .or_else(|| model.first())
                .copied();
            let actual = (&compact).pop_from((), start).map(|row| row.index());
            assert_eq!(actual, expected);
            if let Some(index) = expected {
                model.remove(&index);
                cursor = (index as u8).wrapping_add(1);
            }
        }
        assert_eq!(compact.is_empty(()), model.is_empty());
        assert_eq!(
            (&compact).find((), index).map(|row| row.index()),
            model.range(index..).next().copied()
        );
        assert_eq!(row.contains(()), model.contains(&index));
    }
    for index in model {
        let removed = (&mut compact)
            .pop_from((), 0)
            .expect("remaining compact member");
        assert_eq!(removed.index(), index);
    }
    assert!(compact.is_empty(()));
    assert!(bitmap::raw::Row::try_new(&compact, 255).is_err());
    assert!((&compact).find((), 255).is_none());
}

#[test]
fn wraps_domain() {
    let mut owner = Bitmap::try_new(
        bitmap::Shape::<NonZero<u32>, u32>::new(NonZero::new(256).expect("bits")),
        bitmap::Fill::Empty,
    )
    .expect("compact fixture");
    for index in [0, 63, 64, 127, 128, 191, 192, 255] {
        bitmap::raw::Row::clamp(&owner, index).update::<true>(());
    }
    let mut cursor = 255u8;
    for expected in [255, 0, 63, 64, 127, 128, 191, 192] {
        let start = usize::from(cursor);
        let removed = (&mut owner).pop_from((), start).expect("cyclic member");
        assert_eq!(removed.index(), expected);
        cursor = (expected as u8).wrapping_add(1);
    }
    assert!(owner.is_empty(()));
}
