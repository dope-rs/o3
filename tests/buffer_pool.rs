pub mod common;

use std::{array, iter, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        pool::{Error, REENTRANT, Reentrant},
    },
};
use o3::{
    alloc,
    buffer::{
        self,
        pool::{self, Fixed, Growing, Layout, Pool, owners, state::Uninit},
        raw::Slices,
        write::{Sink as _, consume::Consume},
    },
    mem::raw::Storage,
};

#[global_allocator]
static ALLOCATOR: Reentrant = Reentrant;

const FIXED_CAP: usize = 64 * 1024;
type FixedPool = Pool<Uninit, owners::Plain<Fixed<1, FIXED_CAP>>>;

fn recycle<L: Into<Layout>>(layout: L, slots: usize, capacity: usize)
where
    owners::Plain<L>: buffer::raw::Backing,
{
    let pool = Pool::<Uninit, owners::Plain<L>>::try_from(layout).expect("pool");
    let block = vec![b'x'; capacity];
    {
        let mut cursor = pool.cursor().expect("first slot");
        cursor.write_slice(&block).expect("full slot");
        Capacity(0).rejects(cursor.write_byte(b'e'), 1);
        assert_eq!(cursor.as_ref(), block);
        assert_eq!(pool.acquire().is_none(), slots == 1);
    }
    assert_eq!(pool.available(), slots);
    let mut cursor = pool.cursor().expect("reused slot");
    cursor.write_slices([b"ab", b"cde"]).expect("two slices");
    Capacity(capacity - 5).rejects(cursor.write_slices([&block[4..], &[]]), capacity - 4);
    assert_eq!(cursor.as_ref(), b"abcde");
}

#[test]
fn recycles_pool_leases() {
    recycle(Fixed::<1, FIXED_CAP>::new(), 1, FIXED_CAP);
    recycle(Layout::new(2, 31).expect("runtime layout"), 2, 31);
}

#[test]
fn publishes_suffix() {
    let layout = pool::Width::<8>::new(1).expect("one fixed slot");
    let pool = Pool::try_from(layout).expect("pool");
    let mut cursor = pool.view().expect("free slot");
    cursor.write_slice(b"abcdef").expect("six bytes fit");
    let suffix = cursor.as_ref().as_ptr().wrapping_add(2);
    let mut store = Storage::filled(cursor, ());
    let mut live = store.occupied().expect("retained cursor");
    live.get_mut().try_advance(2).expect("short completion");
    Capacity(4).rejects(live.get_mut().try_advance(5), 5);
    let Ok(chunk) = pool::Cursor::chunk::<8>(live) else {
        unreachable!("suffix")
    };
    assert_eq!(chunk.bytes(), b"cdef");
    assert_eq!(chunk.bytes().as_ptr(), suffix);
    let mut live = store.occupied().expect("retained suffix");
    live.get_mut().try_advance(4).expect("exact completion");
    let mut empty = pool::Cursor::chunk::<8>(live).err().expect("empty");
    let mut spare = empty.get_mut().replace();
    assert_eq!(spare.write(b"next"), 4);
    assert_eq!(spare.commit_slice(), b"next");
    empty.clear();
    assert_eq!(pool.available(), 1);
}

#[test]
fn reuses_consumed_prefix() {
    let pool = FixedPool::try_from(Fixed::new()).expect("pool");
    let mut lease = pool.cursor().expect("free slot");
    lease.write_slice(b"abcd").expect("initial prefix");
    lease.try_consume(3).expect("consume prefix");
    lease.write_slice(b"efgh").expect("append");
    assert_eq!(lease.as_ref(), b"defgh");
    let fill = vec![b'x'; FIXED_CAP - lease.remaining()];
    lease.write_slice(&fill).expect("compact and fill");
    assert!(lease.write_byte(b'i').is_err());
    assert_eq!(&lease.as_ref()[..5], b"defgh");
}

#[test]
fn grows_to_plan_limit() {
    for slots in [0, 3] {
        let plan = Layout::new(slots, 8).expect("plan");
        assert_eq!(plan.slots() as usize, slots);
        let (pool, build) = Tracker::activity(|| Growing::try_new(plan));
        let pool = pool.expect("pool");
        if slots == 0 {
            build.assert_idle();
        }
        let mut leases = Vec::with_capacity(slots);
        for _ in 0..slots {
            leases.push(pool.try_acquire().expect("growth").expect("slot"));
        }
        Tracker::assert_idle(|| {
            assert!(pool.is_full());
            assert!(pool.try_acquire().expect("full").is_none());
            assert!(pool.try_borrow().expect("full").is_none());
        });
        if leases.pop().is_some() {
            assert!(
                Tracker::assert_idle(|| pool.try_acquire())
                    .expect("reuse")
                    .is_some()
            );
        }
    }
}

#[test]
fn leases_survive_pool_drop() {
    let total = Tracker::begin();
    let pool = Growing::try_new(Fixed::<64, 8>::LAYOUT).expect("bounded pool");
    let mut leases: [pool::Span; 64] =
        array::from_fn(|_| pool.try_acquire().expect("allocation").expect("slot"));
    let owner = Tracker::begin();
    drop(pool);
    owner.assert_freed(1, 7 * size_of::<Pool>());
    leases[0]
        .try_append(b"lifetime")
        .expect("retained slot")
        .commit();
    assert_eq!(leases[0].as_slice(), b"lifetime");
    drop(leases);
    let total = total.finish();
    assert_eq!((total.allocations, total.deallocations), (8, 8));
    assert_eq!(total.allocated_bytes, total.deallocated_bytes);
}

#[test]
fn commits_exact_source() {
    let pool = pool::Pool::try_new(1, 8).expect("copy pool");
    Tracker::assert_idle(|| {
        let mut target = pool.acquire().expect("free copy slot");
        target.try_append(b"ab").expect("initial prefix").commit();
        let pointer = target.as_slice().as_ptr();
        Capacity(6).rejects(pool::Append::try_prefixed(&mut target, [], [b"1234567"]), 7);
        assert_eq!(target.as_slice(), b"ab");
        pool::Append::try_prefixed(&mut target, [], [b"cd", b"", b"efgh"])
            .expect("complete copy fits")
            .commit();
        let owner = target.freeze();
        assert_eq!(owner.as_ref(), b"abcdefgh");
        assert_eq!(owner.as_ref().as_ptr(), pointer);
        assert_eq!(pool.available(), 0);
    });
    assert_eq!(pool.available(), 1);
}

#[test]
fn bounds_sources_once() {
    assert!(matches!(Slices::try_new([b"".as_slice(); 3]), Ok(None)));
    const CHUNK: usize = 1 << 20;
    let chunk = vec![0; CHUNK];
    Capacity(CHUNK - 1).rejects(Slices::try_new([chunk.as_slice(); 4096]), CHUNK);
}

#[test]
fn preserves_alloc_failure() {
    for allowed in 0..=1 {
        let source = Slices::try_new([b"ab".as_slice(), b"cd"])
            .expect("bounded")
            .expect("nonempty");
        let (owned, count) = Tracker::count(|| Tracker::fail_after(allowed, || source.try_owned()));
        assert_eq!(count, allowed);
        if allowed == 0 {
            assert!(matches!(owned, Err(alloc::Exhausted)));
        } else {
            assert_eq!(owned.expect("copy").as_ref(), b"abcd");
        }
    }
}

#[test]
fn rolls_back_growth() {
    for (slots, groups) in [(1, 1), (4, 3), (u32::MAX as usize, 33)] {
        let plan = Layout::new(slots, 32).expect("plan");
        let (create, counts) =
            Tracker::measure(|| Tracker::fail_after(1, || Growing::try_new(plan)));
        assert!(matches!(create, Err(alloc::Exhausted)));
        let bytes = groups * size_of::<Pool>();
        assert_eq!(counts, [1, bytes, 1, bytes]);
    }

    let pool = Growing::try_new(Fixed::<4, 32>::LAYOUT).expect("pool");
    let lease = pool.try_acquire().expect("warm").expect("slot");
    Tracker::assert_idle(|| {
        let failed = Tracker::fail_after(0, || pool.try_acquire());
        assert!(matches!(failed, Err(alloc::Exhausted)));
        assert_eq!((lease.capacity().get(), lease.len()), (32, 0));
        drop(lease);
        assert!(pool.try_acquire().expect("reuse").is_some());
    });
}

#[test]
fn rechecks_reentry() {
    REENTRANT.with_borrow_mut(|owner| {
        let (growing, observed) = Reentrant::on_alloc(|| Growing::try_new(Fixed::<2, 8>::LAYOUT));
        assert!(matches!(observed, Err(Error::Borrow(_))));
        *owner = Some(growing.expect("pool"));
    });
    REENTRANT.with_borrow(|owner| {
        let growing = owner.as_ref().expect("pool");
        let first = growing.try_borrow().expect("warm").expect("slot");
        let ((second, observed), activity) =
            Tracker::activity(|| Reentrant::on_alloc(|| growing.try_borrow()));
        observed.expect("shared observer");
        let second = second.expect("allocation").expect("reentrant group");
        assert_eq!((activity.allocations, activity.deallocations), (2, 1));
        assert!(growing.is_full());
        drop((first, second));
        let free =
            iter::from_fn(|| growing.try_borrow().expect("released slot")).collect::<Vec<_>>();
        assert_eq!(free.len(), 2);
    });
    REENTRANT.with_borrow_mut(|owner| drop(owner.take()));
}

#[test]
fn borrows_across_growth() {
    let plan = Layout::new(5, 8).expect("plan");
    let pool = Growing::try_warm(plan, NonZero::new(2).expect("warm")).expect("pool");
    assert!(!pool.is_full());
    let warm = Tracker::begin();
    let mut span = pool.try_borrow().expect("warm").expect("slot");
    span.try_append(b"body").expect("fits").commit();
    let first = span.freeze();
    let pointer = first.as_ref().as_ptr();
    let clone = first.try_clone().expect("retained");
    let second = pool.try_borrow().expect("warm").expect("slot");
    let failed = Tracker::fail_after(0, || pool.try_borrow());
    assert!(matches!(failed, Err(alloc::Exhausted)));
    warm.finish().assert_idle();
    assert!(!pool.is_full());
    let grown: [_; 3] = array::from_fn(|_| pool.try_borrow().expect("growth").expect("slot"));
    assert!(pool.is_full());
    assert!(pool.try_borrow().expect("full").is_none());
    assert_eq!(first.as_ref(), b"body");
    assert_eq!(first.as_ref().as_ptr(), pointer);
    drop(first);
    assert!(pool.is_full());
    assert_eq!(clone.as_ref(), b"body");
    drop(clone);
    assert!(!pool.is_full());
    Tracker::assert_idle(|| {
        let span = pool.try_borrow().expect("reuse").expect("slot");
        assert_eq!(span.as_slice().as_ptr(), pointer);
        assert!(pool.is_full());
    });
    drop((second, grown));
    let free = iter::from_fn(|| pool.try_borrow().expect("reuse")).collect::<Vec<_>>();
    assert_eq!(free.len(), 5);
}

#[test]
fn rejects_warm() {
    for (maximum, request) in [(0, 1), (2, 3)] {
        let plan = Layout::new(maximum, 8).expect("plan");
        let request = NonZero::new(request).expect("nonzero");
        let result = Tracker::assert_idle(|| Growing::try_warm(plan, request));
        assert!(matches!(
            result,
            Err(pool::GrowingError::Warm { requested, maximum: limit })
                if requested == request && limit as usize == maximum
        ));
    }

    let plan = Fixed::<2, 8>::LAYOUT;
    let warm = NonZero::new(2).expect("warm");
    for allowed in 0..2 {
        let (result, [allocs, bytes, frees, freed]) =
            Tracker::measure(|| Tracker::fail_after(allowed, || Growing::try_warm(plan, warm)));
        assert!(matches!(
            result,
            Err(pool::GrowingError::Exhausted(alloc::Exhausted))
        ));
        assert_eq!((allocs, frees, freed), (allowed, allowed, bytes));
    }
}
