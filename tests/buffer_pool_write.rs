pub mod common;

use std::mem::MaybeUninit;

use common::{
    alloc::system::Tracker,
    buffer::{domain::Capacity, pool::Prefix, scatter::Pair},
};
use o3::buffer::{
    bytes::bounded::Value,
    pool::{self, Fill, Limit, Pool, Width},
    write::{self, Commit, Init as _, Sink, consume::Consume},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn publishes_bounded_write() {
    let mut span = pool::Span::try_new(6).expect("slot");
    span.try_init(b"x").expect("prefix");
    span.try_init(Pair).expect("admitted bound");
    Capacity(1).rejects(span.try_init(Pair), 5);
    assert_eq!(span.as_ref(), b"xabcd");
}

#[test]
fn preserves_rejected_tail() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let slot = pool.cursor().expect("slot");
    let mut cursor = Prefix(b"abcdef").try_shift(slot, 4).expect("shift");
    let position = cursor.as_ref().as_ptr();
    Capacity(6).rejects(cursor.try_append(b"1234567"), 7);
    assert_eq!(cursor.as_ref(), b"ef");
    assert_eq!(cursor.as_ref().as_ptr(), position);
    assert_eq!(cursor.write(b"1234567"), 6);
    assert_eq!(cursor.as_ref(), b"ef123456");
}

#[test]
fn discards_unwritten_input() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let slot = pool.cursor().expect("slot");
    let mut cursor = Prefix(b"abcdef").try_shift(slot, 4).expect("shift");
    assert!(cursor.try_append(b"123456").is_ok());
    assert_eq!(cursor.as_ref(), b"ef");
    assert_eq!(cursor.spare_len(), 6);
    cursor.write_slice(b"gh").expect("reuse");
    assert_eq!(cursor.as_ref(), b"efgh");
}

#[test]
fn publishes_borrowed_input() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let mut cursor = pool.view().expect("slot");
    let mut spare = cursor.spare();
    assert_eq!(spare.write(b"abcdefgh"), 8);
    Commit::commit(spare);
    cursor.try_consume(6).expect("shift");
    assert_eq!(cursor.spare().write(b"654321"), 6);
    assert_eq!(cursor.as_ref(), b"gh");
    let mut spare = cursor.spare();
    assert_eq!(spare.write(b"123456"), 6);
    Commit::commit(spare);
    assert_eq!(cursor.as_ref(), b"gh123456");
    assert_eq!(pool.available(), 0);
    drop(cursor);
    assert_eq!(pool.available(), 1);
}

#[test]
fn replaces_fixed_slot() {
    let layout = Width::<8>::new(1).expect("layout");
    let pool = Pool::try_from(layout).expect("pool");
    let mut cursor = pool.view().expect("free slot");
    let mut spare = cursor.replace();
    assert_eq!(spare.write(b"first"), 5);
    assert_eq!(spare.write(b"next"), 3);
    assert_eq!(spare.commit_slice(), b"firstnex");
}

#[test]
fn bounds_admitted_writes() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let span = pool.try_copy_mut(b"ef").expect("fits").expect("slot");
    let identity = String::from("frame");
    let origin = identity.as_ptr();
    let (span, identity, error) = Limit::try_from(span, 7, identity).err().expect("quota");
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room), (7, 6));
    assert_eq!(span.as_ref(), b"ef");
    assert_eq!(identity.as_ptr(), origin);
    let mut limit = Limit::try_from(span, 5, identity).expect("fits");
    limit.write_group(b"g", b"h", b"i").expect("group");
    Capacity(2).rejects(limit.write_group(b"j", b"k", b"l"), 3);
    assert_eq!(limit.remaining(), 2);
    drop(pool);
    let (mut span, identity) = unsafe { write::raw::Cursor::initialize(limit, b"jk") };
    assert_eq!(span.as_ref(), b"efghijk");
    span.as_mut_slice().fill(0);
    assert_eq!(span.as_ref(), &[0; 7]);
    assert_eq!(identity.as_ptr(), origin);
}

#[test]
fn admits_before_acquiring() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let name = String::from("delivery");
    let held = pool.cursor().expect("slot");
    assert!(held.is_empty());
    let (identity, error) = Limit::try_bind(&pool, 9, name.as_str())
        .err()
        .expect("capacity");
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room), (9, 8));
    let bound = Limit::try_bind(&pool, 8, identity).expect("full slot");
    assert_eq!(bound.remaining(), 8);
    assert!(bound.acquire().is_none());
    let (_, identity) = bound.into_parts();
    assert_eq!(identity.as_ptr(), name.as_ptr());
    drop(held);

    let mut limit = Limit::try_bind(&pool, 5, identity)
        .expect("fits")
        .acquire()
        .expect("reused");
    assert_eq!(pool.available(), 0);
    limit.write_slice(b"abc").expect("prefix");
    Capacity(2).rejects(limit.write_slice(b"def"), 3);
    assert_eq!((limit.remaining(), limit.as_ref()), (2, &b"abc"[..]));
    limit.write_slice(b"de").expect("exact");
    assert_eq!(limit.remaining(), 0);
    let (span, identity) = limit.into_parts();
    assert_eq!(span.as_ref(), b"abcde");
    assert_eq!(identity.as_ptr(), name.as_ptr());
    drop(span);
    assert_eq!(pool.available(), 1);
}

#[test]
fn fills_fixed_bounds() {
    let layout = Width::<8>::new(1).expect("width");
    let pool = Pool::try_from(layout).expect("pool");
    let mut cursor = pool.cursor().expect("slot");
    cursor.write_slice(b"previous").expect("fits");
    cursor.consume_max(2);
    let short = Value::try_from(b"ab".as_slice()).expect("bounded");
    let (fill, first) = Fill::new(&mut cursor).write::<4, 4>(short);
    fill.finish(b"cdef".into());
    first[0] = b'A';
    assert_eq!(cursor.as_ref(), b"Abcdef");
    assert_eq!(cursor.spare_len(), 2);
}

#[test]
fn appends_in_place() {
    let pool = Pool::try_new(1, 16).expect("pool");
    let mut cursor = pool.cursor().expect("slot");
    let scope = Tracker::begin();
    cursor
        .write_slices([b"head", b"", b"body", b"tail"])
        .expect("scatter");
    cursor.try_consume(8).expect("shift");
    Capacity(4).rejects(cursor.try_consume(usize::MAX), usize::MAX);
    assert_eq!(cursor.as_ref(), b"tail");
    cursor.as_mut().copy_from_slice(b"TAIL");
    cursor
        .try_append(b"0123456789ab")
        .expect("compact")
        .commit();
    assert_eq!(cursor.as_ref(), b"TAIL0123456789ab");
    assert_eq!(cursor.consume_max(usize::MAX), 16);
    assert!(cursor.as_ref().is_empty());
    assert!(cursor.as_mut().is_empty());
    cursor.write_slice(b"new").expect("reuse");
    scope.finish().assert_idle();
    assert_eq!(cursor.as_ref(), b"new");
}

#[test]
fn fills_in_place() {
    let layout = Width::<32>::new(1).expect("width");
    let pool = Pool::try_from(layout).expect("pool");
    let mut cursor = pool.cursor().expect("slot");
    let mut source = [b's'; 28];
    source[27] = b'T';
    let scope = Tracker::begin();
    for _ in 0..16 {
        let (fill, head) = Fill::new(&mut cursor).write::<4, 28>(b"head".into());
        fill.finish(Value::from(&source));
        head[0] = b'H';
    }
    scope.finish().assert_idle();
    assert_eq!(
        cursor.as_ref().split_at(4),
        (b"Head".as_slice(), source.as_slice())
    );
}

#[test]
fn retains_beyond_pool() {
    use o3::buffer::{View, hold, storage::Shared};
    use o3::mem::slot;

    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let scope;
        let retained = {
            let pool = Pool::try_new(1, 16).expect("pool");
            let mut span = pool.borrow().expect("slot");
            span.try_append(b"payload").expect("payload fits").commit();
            let source = span.freeze();
            let plan = View::new(&source).try_get(1..6).expect("range");
            let pointer = plan.as_slice().as_ptr();
            scope = Tracker::begin();
            let mut retained = MaybeUninit::<Shared<hold::Owner<'_>>>::uninit();
            let retained =
                hold::raw::Retain::try_retain(plan, budget, slot::Vacant::new(&mut retained))
                    .expect("independent edge")
                    .into_inner();
            assert_eq!(retained.as_ref().as_ptr(), pointer);
            retained
        };
        scope.finish().assert_idle();
        assert_eq!(budget.resident(), 0);
        let ((), freed) = Tracker::activity(move || assert_eq!(retained.as_ref(), b"ayloa"));
        assert_eq!(freed.allocations, 0);
        assert_eq!(freed.deallocations, 1);
    });
}

#[test]
fn appends_repeated() {
    let mut span = pool::Span::try_new(6).expect("slot");
    span.try_append(b"x").expect("prefix").commit();
    Capacity(5).rejects(pool::Append::try_repeated(&mut span, b"ab", 2, b"yz"), 6);
    Capacity(5).rejects(
        pool::Append::try_repeated(&mut span, b"ab", usize::MAX, b"z"),
        usize::MAX,
    );
    let batch = pool::Append::try_repeated(&mut span, b"ab", 2, b"z").expect("exact");
    assert_eq!(batch.as_slice(), b"x");
    batch.commit();
    assert_eq!(span.as_ref(), b"xababz");
}

#[test]
fn writes_pattern() {
    use common::buffer::scatter::Record;
    use pool::pattern::Slot;

    let layout = pool::Layout::new(1, 39).expect("layout");
    Capacity(39).rejects(Slot::<_, Record<40>>::try_new(layout), 40);
    let admitted = Slot::<_, Record<39>>::try_new(layout).expect("exact");
    let pool = admitted.try_pool().expect("pool");
    let slot = pool.acquire().expect("slot");
    let items = [b"ab".as_slice(), b"x"];
    let span = slot
        .try_write::<Record<39>, Record<11>, _, 2>(items, |item, fields| {
            let tail = fields.split::<Record<5>, Record<6>>(|first| first.write(b"z".into()));
            tail.write(Value::<_, 2>::try_from(item).expect("bounded"));
        })
        .map_err(|(_, items)| items)
        .expect("pattern");
    assert_eq!(
        span.as_ref(),
        b"[\0\0\0\x11(\0\0\0\x01z\0\0\0\x02ab)][\0\0\0\x10(\0\0\0\x01z\0\0\0\x01x)]."
    );
    drop(span);
    let slot = pool.acquire().expect("returned");
    let (span, returned) = slot
        .try_write::<Record<39>, Record<12>, _, 2>(items, |_, _| unreachable!("rejected"))
        .err()
        .expect("maximum exceeds admission");
    assert!(span.is_empty());
    assert_eq!(returned, items);
}

#[test]
fn retains_fixed_bound() {
    use o3::base::num::bounded;
    use pool::pattern::Slot;

    type Limit = bounded::raw::U32<4, 8>;
    let pool = Pool::try_from(pool::Fixed::<1, 8>::new()).expect("pool");
    let mut slot = Slot::<_, Limit, 2, 1>::claim(&pool).expect("slot");
    slot.body(Limit::exact::<8>())
        .write_slice(b"stale")
        .expect("fits");
    assert_eq!(slot.body(Limit::exact::<4>()).remaining(), 1);
    assert!(slot.nonempty().is_none());

    let mut slot = Slot::<_, Limit, 2, 1>::claim(&pool).expect("released");
    let mut body = slot.body(Limit::exact::<8>());
    let (count, bytes) = unsafe { body.spare_parts() };
    let address = bytes.as_ptr().cast::<u8>();
    assert_eq!(bytes.len(), 5);
    bytes[..2].write_copy_of_slice(b"ab");
    *count = 2;
    let frozen = slot.nonempty().expect("written").finish(*b"Hi", *b"!");
    assert_eq!(frozen.extent().get(), 5);
    assert_eq!(frozen.as_span().as_ref().as_ptr().wrapping_add(2), address);
    drop(pool);
    assert_eq!(frozen.into_span().as_slice(), b"Hiab!");
}
