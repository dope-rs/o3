pub mod common;

use std::array;

use common::{
    alloc::system::Tracker,
    buffer::{domain::Capacity, pool::Prefix},
};
use o3::buffer::{
    pool::{self, owners, state},
    raw::{Backing, Target},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn admission_is_atomic() {
    let mut lease = pool::Span::try_new(8).expect("span");
    let source = b"abc";
    Tracker::assert_idle(|| lease.try_append(source).expect("fits").commit());
    assert_eq!(lease.as_slice(), source);
    let address = lease.as_slice().as_ptr();
    Capacity(5).rejects(lease.try_append(b"123456"), 6);
    assert_eq!(lease.as_slice(), source);
    assert_eq!(
        lease.try_append(b"12345").expect("pending").as_slice(),
        source
    );
    assert_eq!(lease.as_slice(), source);
    lease.try_append(b"12345").expect("exact suffix").commit();
    assert_eq!(lease.as_slice(), b"abc12345");
    assert_eq!(lease.as_slice().as_ptr(), address);
    lease.try_append(b"").expect("empty suffix").commit();
    lease.truncate(3);
    lease.try_append(b"!").expect("after truncation").commit();
    lease.as_mut_slice().make_ascii_uppercase();
    assert_eq!(lease.as_slice(), b"ABC!");
}

#[test]
fn retains_prefix_sources() {
    let mut lease = pool::Span::try_new(8).expect("span");
    let parts = [b"ab".as_slice(), b"cdef"];
    Tracker::assert_idle(|| {
        Capacity(8).rejects(pool::Append::try_prefixed(&mut lease, *b"<>!", parts), 9);
        assert!(lease.is_empty());
        let append = pool::Append::try_prefixed(&mut lease, *b"<>", parts).expect("exact");
        assert!(append.as_slice().is_empty());
        append.commit();
    });
    assert_eq!(lease.as_slice(), b"<>abcdef");
}

#[test]
fn copies_fixed_sources() {
    let layout = pool::Width::<16>::new(1).expect("one fixed-width slot");
    let pool = pool::Pool::<state::Uninit, _>::try_from(layout).expect("pool");
    let mut lease = Tracker::assert_idle(|| {
        let lease = pool
            .copy(pool::Fragments::new([b"abcd", b"efgh", b"ijkl", b"mnop"]))
            .expect("the fixed-width slot is available");
        assert_eq!(lease.as_slice(), b"abcdefghijklmnop");
        let pointer = lease.as_slice().as_ptr();
        assert!(pool.copy(pool::Fragments::new([b"next"; 4])).is_none());
        drop(lease);
        let reused = pool
            .copy(pool::Fragments::new([b"next"; 4]))
            .expect("the fixed-width slot was returned");
        assert_eq!(reused.as_slice().as_ptr(), pointer);
        reused
    });
    Tracker::assert_idle(|| drop(pool));
    assert_eq!(lease.as_mut_slice(), b"nextnextnextnext");
}

#[test]
fn retains_exact_output() {
    let pool = pool::Pool::<state::Initialized>::try_new(1, 8).expect("pool");
    let mut lease = pool.acquire().expect("slot");
    Prefix(b"comp").fill(&mut lease);
    Tracker::assert_idle(|| Prefix(b"lete").fill(&mut lease));
    assert_eq!(lease.as_slice(), b"complete");
    lease.as_mut_slice().make_ascii_uppercase();
    assert_eq!(lease.as_slice(), b"COMPLETE");
    assert_eq!(unsafe { lease.spare() }.len(), 0);
}

#[test]
fn lease_outlives_pool() {
    let pool = pool::Pool::<state::Initialized>::try_new(1, 8).expect("pool");
    let mut lease = pool.acquire().expect("slot");
    drop(pool);
    Prefix(b"body").fill(&mut lease);
    assert_eq!(lease.as_slice(), b"body");
}

#[test]
fn keeps_initialized_bytes() {
    assert_eq!(
        size_of::<pool::Pool<state::Initialized>>(),
        size_of::<pool::Pool>(),
    );
    let pool = pool::Pool::<state::Initialized>::try_new(1, 8).expect("pool");
    {
        let mut lease = pool.acquire().expect("slot");
        assert_eq!(unsafe { lease.spare().assume_init_ref() }, &[0; 8]);
        Prefix(b"BODY").fill(&mut lease);
        assert_eq!(lease.as_slice(), b"BODY");
    }

    let mut reused = pool.acquire().expect("slot");
    assert_eq!(&unsafe { reused.spare().assume_init_ref() }[..4], b"BODY");
    Prefix(b"new").fill(&mut reused);
    let frozen = reused.freeze();
    assert_eq!(frozen.as_ref(), b"new");
    assert!(pool.acquire().is_none());
    drop(frozen);
    assert!(pool.acquire().is_some());
}

fn geometry<S: state::State, L: Into<pool::Layout>>(
    layout: L,
    slots: usize,
    capacity: usize,
) -> usize
where
    owners::Plain<L>: Backing,
{
    let (pool, build) = Tracker::activity(|| pool::Pool::<S, owners::Plain<L>>::try_from(layout));
    let pool = pool.expect("pool allocation");
    assert_eq!((build.allocations, build.deallocations), (1, 0));
    assert_eq!((pool.slots(), pool.available()), (slots, slots));
    assert_eq!(pool.capacity().get() as usize, capacity);
    let lease = Tracker::assert_idle(|| pool.acquire());
    assert_eq!(lease.is_some(), slots != 0);
    let closed = Tracker::begin();
    drop(pool);
    if let Some(lease) = lease {
        closed.finish().assert_idle();
        assert!(lease.is_empty());
        let released = Tracker::begin();
        drop(lease);
        released.assert_freed(1, build.allocated_bytes);
    } else {
        closed.assert_freed(1, build.allocated_bytes);
    }
    build.allocated_bytes
}

#[test]
fn pool_geometry() {
    for (slots, capacity) in [(0, 1), (1, 1), (2, 3), (3, 17), (5, 127), (11, 4093)] {
        let layout = pool::Layout::new(slots, capacity).expect("layout");
        geometry::<state::Uninit, _>(layout, slots, capacity);
    }
    let layout = pool::Layout::new(2, 32).expect("layout");
    assert_eq!(layout.slots(), 2);
    assert_eq!(geometry::<state::Uninit, _>(layout, 2, 32), 112);
    geometry::<state::Initialized, _>(layout, 2, 32);
    geometry::<state::Initialized, _>(pool::Fixed::<0, 1>::new(), 0, 1);
    geometry::<state::Initialized, _>(pool::Fixed::<1, 3>::new(), 1, 3);
    geometry::<state::Initialized, _>(pool::Fixed::<7, 17>::new(), 7, 17);
    geometry::<state::Uninit, _>(pool::Width::<13>::new(5).expect("width"), 5, 13);
}

#[test]
fn erases_fixed_backing() {
    let (created, build) = Tracker::activity(|| {
        pool::Pool::<state::Initialized, owners::Plain<pool::Fixed<2, 17>>>::try_from(
            pool::Fixed::new(),
        )
    });
    let pool = created.expect("allocate two fixed output slots");
    let [first, last] = Tracker::assert_idle(|| {
        let mut spans: [_; 2] =
            array::from_fn(|_| pool.acquire().expect("acquire a distinct slot"));
        for (span, bytes) in spans.iter_mut().zip([b"first", b"other"]) {
            Prefix(bytes).fill(span);
        }
        let shared = spans.map(|span| span.freeze().into_shared());
        drop(pool);
        shared
    });
    assert_eq!(first.as_ref(), b"first");
    assert_eq!(last.as_ref(), b"other");
    Tracker::assert_idle(|| drop(first));
    let released = Tracker::begin();
    drop(last);
    released.assert_freed(1, build.allocated_bytes);
}

#[test]
fn rejects_before_alloc() {
    use pool::LayoutError::{PlainArray, SlotsTooWide, ZeroCapacity};

    let max = u32::MAX;
    let array = PlainArray {
        slots: max,
        capacity: max,
    };
    for (slots, capacity, error) in [
        (max as usize, max as usize, array),
        (1, 0, ZeroCapacity),
        (usize::MAX, 1, SlotsTooWide),
    ] {
        let result = Tracker::assert_idle(|| pool::Pool::<state::Uninit>::try_new(slots, capacity));
        assert_eq!(result.err(), Some(pool::CreateError::Layout(error)));
    }
}

#[test]
fn exhaustion_keeps_failure() {
    type Fixed = owners::Plain<pool::Fixed<3, 17>>;
    Tracker::assert_idle(|| {
        let runtime = Tracker::fail_after(0, || pool::Pool::<state::Uninit>::try_new(3, 17));
        assert!(matches!(
            runtime,
            Err(pool::CreateError::Exhausted(o3::alloc::Exhausted))
        ));
        let fixed = Tracker::fail_after(0, || {
            pool::Pool::<state::Initialized, Fixed>::try_from(pool::Fixed::new())
        });
        assert!(matches!(fixed, Err(o3::alloc::Exhausted)));
    });
}
