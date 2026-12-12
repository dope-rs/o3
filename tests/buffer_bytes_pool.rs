pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::num::NonZero;

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::{
    base::cell::region,
    buffer::{
        self,
        bytes::{TryRetain, scope},
        pool, resident, storage,
        write::consume::{self, Consume as _},
    },
};

fn is_within(outer: &[u8], inner: &[u8]) -> bool {
    let (outer, inner) = (outer.as_ptr_range(), inner.as_ptr_range());
    outer.start <= inner.start && inner.end <= outer.end
}

fn rsplit<'a, 'id, const N: usize>(
    view: scope::View<'a, 'id>,
) -> Result<(&'a [u8; N], scope::Range<'id>), consume::Error> {
    let bytes = view.as_slice();
    let Some((prefix, tail)) = bytes.split_last_chunk::<N>() else {
        return Err(consume::Error::new(
            NonZero::<usize>::MIN.saturating_add(N.saturating_sub(1)),
            bytes.len(),
        ));
    };
    let range = view.try_get(0..prefix.len()).expect("prefix range");
    Ok((tail, range))
}

#[test]
fn promotes_scoped_pool() {
    let held = {
        let created = pool::Pool::try_new(1, 16);
        let pool = created.expect("scoped retention pool must be constructible");
        let mut span = pool.borrow().expect("pool slot");
        span.try_append(b"abcdef").expect("bytes fit").commit();
        let source = span.as_ref()[1..5].as_ptr();
        let result = span.freeze().project(1..5);
        let pooled = result.expect("the pooled range must project");

        assert_eq!(pooled.as_ref(), b"bcde");
        assert_eq!(pooled.as_ref().as_ptr(), source);
        assert_eq!(pool.available(), 0);

        let retained = TryRetain::try_retain(pooled);
        let held = retained.expect("pooled bytes must retain in place");
        assert_eq!(held.as_ref().as_ptr(), source);
        held
    };

    assert_eq!(held.as_ref(), b"bcde");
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
        assert_eq!(shared.as_ref().as_ptr(), held.as_ref().as_ptr());
        assert!(is_within(shared.as_ref(), held.as_ref()));
        assert_eq!(shared.len(), held.len());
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
fn releases_empty_borrow() {
    let created = pool::Pool::try_new(1, 8);
    let pool = created.expect("empty-borrow pool must be constructible");
    let mut span = pool.borrow().expect("pool slot");
    span.try_append(b"abcdef").expect("bytes fit").commit();

    assert_eq!(pool.available(), 0);
    let result = span.freeze().project(3..3);
    let bytes = result.expect("the empty borrowed range must project");
    assert!(bytes.is_empty());
    assert_eq!(pool.available(), 1);
}

#[test]
fn pooled_retains_in_place() {
    let created = pool::Pool::try_new(1, 16);
    let pool = created.expect("in-place retention pool must be constructible");
    let mut span = pool.borrow().expect("single pool slot is available");
    span.try_append(b"pooled").expect("bytes fit").commit();
    let pooled = span.freeze();
    let pointer = pooled.as_ref().as_ptr();

    let allocs = {
        let (result, allocs) = Tracker::count(|| pooled.try_retain());
        let retained = result.expect("pooled bytes must retain in place");
        assert_eq!(retained.as_ref().as_ptr(), pointer);
        assert_eq!(pool.available(), 0);
        allocs
    };
    assert_eq!(allocs, 0);
    assert_eq!(pool.available(), 1);
}

#[test]
fn retains_live_charge() {
    for bytes in [b"bodyTRAILER".as_slice(), b"TRAILER", b"short!"] {
        Capacity(64).scope(|budget| {
            let source = resident::Exact::try_copy(budget.any(), bytes)
                .expect("source allocation")
                .into_shared();
            let pointer = source.as_ref().as_ptr();
            let charge = budget.resident();
            let (result, count) = Tracker::count(|| {
                region::Seed::scope(&mut (), |seed, ()| {
                    let owner = scope::Owner::new(source, seed);
                    let (tail, range) = rsplit::<7>(owner.view())?;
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
fn clamps_owned_prefix() {
    for max in [0, 1, 3, 4, usize::MAX] {
        let source = storage::Shared::try_copy(b"body").expect("source allocation");
        let clone = source.try_clone().expect("shared edge");
        let selected = Tracker::assert_idle(|| buffer::raw::Segment::prefix(clone, max));
        assert_eq!(selected.as_ref(), &b"body"[..max.min(4)]);
        if max != 0 {
            assert_eq!(selected.as_ref().as_ptr(), source.as_ref().as_ptr());
        }
    }
}

#[test]
fn clamps_resident_prefix() {
    for max in [0, 1, 3, 4, usize::MAX] {
        Capacity(4).scope(|budget| {
            {
                let source = resident::Exact::try_copy(budget.any(), b"body")
                    .expect("resident allocation")
                    .into_shared();
                let pointer = source.as_ref().as_ptr();
                let (selected, count) =
                    Tracker::count(|| buffer::raw::Segment::prefix(source, max));
                assert_eq!(count, 0);
                assert_eq!(selected.as_ref(), &b"body"[..max.min(4)]);
                assert_eq!(budget.resident(), if max == 0 { 0 } else { 4 });
                if max != 0 {
                    assert_eq!(selected.as_ref().as_ptr(), pointer);
                }
            }
            assert_eq!(budget.resident(), 0);
        });
    }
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
            let prefix = Tracker::assert_idle(|| buffer::raw::Segment::prefix(clone, max));
            assert!(prefix.is_empty());
            assert!(prefix.scope().is_none());
            assert!(matches!(prefix.try_detach(), Ok(owner) if owner.is_empty()));
        }
        region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(source, seed);
            Capacity(0).rejects(rsplit::<1>(owner.view()), 1);
            let (_, range) = rsplit::<0>(owner.view()).expect("empty selection fits");
            assert!(owner.project(range).is_empty());
        });
    }
}

#[test]
fn consumes_resident_range() {
    Capacity(4).scope(|budget| {
        let mut source = resident::Exact::try_copy(budget.any(), b"body")
            .expect("resident allocation")
            .into_shared();
        let pointer = source.as_ref().as_ptr();
        for amount in [5, usize::MAX] {
            let (result, hot) = Tracker::activity(|| source.try_consume(amount));

            Capacity(4).rejects(result, amount);
            hot.assert_idle();
            assert_eq!(source.as_ref(), b"body");
            assert_eq!(source.as_ref().as_ptr(), pointer);
            assert_eq!(budget.resident(), 4);
        }
        let (result, hot) = Tracker::activity(|| source.try_consume(2));
        result.expect("two byte prefix fits");
        hot.assert_idle();
        assert_eq!(source.as_ref(), b"dy");
        assert_eq!(source.as_ref().as_ptr(), pointer.wrapping_add(2));
        assert_eq!(budget.resident(), 4);
        assert_eq!(source.consume_max(usize::MAX), 2);
        assert!(source.is_empty());
        assert_eq!(budget.resident(), 0);
    });
}
