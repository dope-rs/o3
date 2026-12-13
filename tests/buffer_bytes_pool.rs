pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use common::{
    alloc::system::Tracker,
    buffer::{Trailer, domain::Capacity},
};
use o3::{
    base::cell::region,
    buffer::{
        self,
        bytes::{TryRetain, scope},
        pool, resident, storage,
        write::consume::{self, Consume as _},
    },
};

#[test]
fn promotes_scoped_pool() {
    for (capacity, input, range) in [
        (8, b"abcdef", 3..3),
        (16, b"abcdef", 1..5),
        (16, b"pooled", 0..6),
    ] {
        let pool = pool::Pool::try_new(1, capacity).expect("pool");
        let mut span = pool.borrow().expect("pool slot");
        span.try_append(input).expect("bytes fit").commit();
        assert_eq!(pool.available(), 0);
        let source = span.as_ref().as_ptr().wrapping_add(range.start);
        let expected = &input[range.clone()];
        let frozen = span.freeze();
        let whole = expected.len() == input.len();
        let pooled = if whole {
            frozen
        } else {
            frozen.project(range).expect("range")
        };
        assert_eq!(pooled.as_ref(), expected);
        if expected.is_empty() {
            assert_eq!(pool.available(), 1);
            continue;
        }
        assert_eq!(pooled.as_ref().as_ptr(), source);
        assert_eq!(pool.available(), 0);
        let held = Tracker::assert_idle(|| pooled.try_retain()).expect("retain in place");
        assert_eq!(held.as_ref().as_ptr(), source);
        if whole {
            assert_eq!(pool.available(), 0);
            drop(held);
            assert_eq!(pool.available(), 1);
        } else {
            drop(pool);
            assert_eq!(held.as_ref(), expected);
        }
    }
}

#[test]
fn normalizes_frozen_range() {
    let pool = pool::Pool::try_new(1, 16).expect("pool");
    let frozen = pool
        .try_copy_mut(b"abcdef")
        .expect("bytes fit")
        .expect("pool slot")
        .freeze()
        .into_shared();
    let peer = frozen.try_clone().expect("retained edge");
    let source = frozen.as_ref().as_ptr();
    {
        let mut held = frozen.project(1..5).expect("frozen range");
        let shared = held.try_clone().expect("retained range");
        assert_eq!(held.as_ref(), b"bcde");
        assert_eq!(held.as_ref().as_ptr(), source.wrapping_add(1));
        assert!(std::ptr::eq(shared.as_ref(), held.as_ref()));
        assert_eq!(pool.available(), 0);
        held.try_consume(1).expect("one byte of the retained range");
        assert_eq!(held.as_ref(), b"cde");
        assert_eq!(held.as_ref().as_ptr(), source.wrapping_add(2));
        assert_eq!(shared.as_ref(), b"bcde");
    }
    assert_eq!(pool.available(), 0, "independent frozen sibling remains");
    assert_eq!(peer.as_ref(), b"abcdef");
    let bytes = peer.project(3..3).expect("empty owned range");
    assert!(bytes.is_empty());
    assert_eq!(pool.available(), 1);
}

#[test]
fn retains_live_charge() {
    for bytes in [b"bodyTRAILER".as_slice(), b"TRAILER", b"short!"] {
        Capacity(64).scope(|budget| {
            let source = resident::Exact::try_slices(budget.any(), [bytes])
                .expect("source allocation")
                .into_shared();
            let pointer = source.as_ref().as_ptr();
            let charge = budget.resident();
            let (result, count) = Tracker::count(|| {
                region::Seed::scope(&mut (), |seed, ()| {
                    let owner = scope::Owner::new(source, seed);
                    let Trailer::<7>(tail, range) = owner.view().try_into()?;
                    Ok::<_, consume::Error>((tail[0], owner.project(range)))
                })
            });
            assert_eq!(count, 0);
            if let Some(len) = bytes.len().checked_sub(7) {
                let (header, payload) = result.expect("trailer fits");
                assert_eq!(header, b'T');
                assert_eq!(payload.as_ref(), &bytes[..len]);
                assert_eq!(
                    budget.resident(),
                    if payload.is_empty() { 0 } else { charge }
                );
                if !payload.is_empty() {
                    assert_eq!(payload.as_ref().as_ptr(), pointer);
                }
            } else {
                Capacity(bytes.len()).rejects(result, 7);
            }
            assert_eq!(budget.resident(), 0);
        });
    }
}

#[test]
fn clamps_prefix() {
    use buffer::raw::Retained as _;

    let owner = storage::Shared::try_copy(b"body").expect("source allocation");
    Capacity(4).scope(|budget| {
        for max in [0, 1, 3, 4, usize::MAX] {
            let clone = owner.try_clone().expect("shared edge");
            let plain = Tracker::assert_idle(|| clone.prefix(max));
            let source = resident::Exact::try_slices(budget.any(), [b"body"])
                .expect("resident allocation")
                .into_shared();
            let pointer = source.as_ref().as_ptr();
            let (selected, count) = Tracker::count(|| source.prefix(max));
            assert_eq!(count, 0);
            assert_eq!(plain.as_ref(), &b"body"[..max.min(4)]);
            assert_eq!(selected.as_ref(), plain.as_ref());
            assert_eq!(budget.resident(), if max == 0 { 0 } else { 4 });
            if max != 0 {
                assert_eq!(plain.as_ref().as_ptr(), owner.as_ref().as_ptr());
                assert_eq!(selected.as_ref().as_ptr(), pointer);
            }
            drop(selected);
            assert_eq!(budget.resident(), 0);
        }
    });
}

#[test]
fn keeps_empty_contracts() {
    for mut source in [
        storage::Shared::<resident::State<'_>>::new(),
        storage::Shared::<resident::State<'_>>::from(b"".as_slice()),
        storage::Shared::<resident::State<'_>>::from(<storage::Shared>::default()),
    ] {
        Capacity(0).rejects(source.try_consume(1), 1);
        source.try_consume(0).expect("empty prefix fits");
        for max in [0, 1, usize::MAX] {
            let clone = source.try_clone().expect("empty clone");
            let prefix = Tracker::assert_idle(|| buffer::raw::Retained::prefix(clone, max));
            assert!(prefix.is_empty());
            assert!(prefix.scope().is_none());
            assert!(matches!(prefix.try_detach(), Ok(owner) if owner.is_empty()));
        }
        region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(source, seed);
            Capacity(0).rejects(Trailer::<1>::try_from(owner.view()), 1);
            let Trailer::<0>(_, range) = owner.view().try_into().expect("empty selection fits");
            assert!(owner.project(range).is_empty());
        });
    }
}

#[test]
fn consumes_resident_range() {
    Capacity(4).scope(|budget| {
        let mut source = resident::Exact::try_slices(budget.any(), [b"body"])
            .expect("resident allocation")
            .into_shared();
        let pointer = source.as_ref().as_ptr();
        for amount in [5, usize::MAX] {
            let result = Tracker::assert_idle(|| source.try_consume(amount));
            Capacity(4).rejects(result, amount);
            assert_eq!(source.as_ref(), b"body");
            assert_eq!(source.as_ref().as_ptr(), pointer);
            assert_eq!(budget.resident(), 4);
        }
        Tracker::assert_idle(|| source.try_consume(2)).expect("two byte prefix fits");
        assert_eq!(source.as_ref(), b"dy");
        assert_eq!(source.as_ref().as_ptr(), pointer.wrapping_add(2));
        assert_eq!(budget.resident(), 4);
        assert_eq!(source.consume_max(usize::MAX), 2);
        assert!(source.is_empty());
        assert_eq!(budget.resident(), 0);
    });
}
