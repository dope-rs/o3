pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{Counted, domain::Capacity},
};
use o3::buffer::{
    Residency as _, View,
    hold::{Charge, Overflow},
    raw::Input,
    segments::raw::Data,
    storage::Shared,
    write::consume::{self, Consume as _, scope},
};

#[test]
fn validates_at_source() {
    let mut source = Counted {
        bytes: *b"abc",
        reads: Cell::new(Some(0)),
    };
    let error = View::new(&source).try_get(0..4).err().expect("too long");
    assert_eq!((error.start(), error.end(), error.len()), (0, 4, 3));
    assert_eq!(source.reads.get(), Some(1));
    let plan = View::new(&source).try_get(0..3).expect("full range");
    assert_eq!(source.reads.get(), Some(2));
    assert_eq!(plan.as_slice(), b"abc");
    assert_eq!(plan.as_slice().as_ptr(), source.bytes.as_ptr());
    let split = Tracker::assert_idle(|| plan.get(0..2).zip(plan.get(2..3)));
    let (head, tail) = split.expect("the two-byte header fits");
    let head = head.as_slice();
    assert_eq!(head, b"ab");
    assert_eq!(head.as_ptr(), source.bytes.as_ptr());
    assert_eq!(tail.as_slice(), b"c");
    let error = tail.try_get(0..2).err().expect("short tail");
    assert_eq!((error.start(), error.end(), error.len()), (0, 2, 1));
    assert_eq!(head, b"ab");
    assert_eq!(source.reads.get(), Some(2));
    let count = NonZero::<usize>::MIN.saturating_add(2);
    let error = Input::from(&mut source)
        .try_prefix::<2>(usize::MAX, count)
        .err();
    assert_eq!(error, Some(scope::Error::Maximum { count, maximum: 2 }));
    let error = Input::from(&mut source).try_prefix::<3>(4, count);
    assert!(matches!(error, Err(scope::Error::Range(e))
        if (e.start(), e.end(), e.len()) == (4, 3, 3)));
    assert_eq!(source.reads.get(), Some(3));
    let pointer = source.bytes.as_ptr();
    {
        let selected = Input::from(&mut source)
            .try_prefix::<3>(1, count)
            .expect("payload fits");
        let payload = selected.view();
        assert_eq!(payload.as_slice(), b"bc");
        assert_eq!(payload.as_slice().as_ptr(), pointer.wrapping_add(1));
    }
    assert_eq!(source.reads.get(), Some(5));
    assert_eq!(source.bytes, *b"abc");
}

#[test]
fn consume_keeps_source() -> Result<(), consume::Error> {
    let source = Shared::try_copy(b"abcdef").expect("shared bytes");
    let mut view = View::new(&source).try_get(1..5).expect("middle");
    let sample = Tracker::begin();
    view.try_consume(1)?;
    Capacity(3).rejects(view.try_consume(usize::MAX), usize::MAX);
    assert_eq!(view.as_slice(), b"cde");
    assert_eq!(view.as_slice().as_ptr(), source.as_ref()[2..].as_ptr());
    view.try_consume(0)?;
    assert_eq!(view.consume_max(usize::MAX), 3);
    view.try_consume(0)?;
    assert!(view.is_empty());
    sample.finish().assert_idle();
    assert_eq!(source.as_ref(), b"abcdef");
    Ok(())
}

#[test]
fn consume_own_prefix() -> Result<(), scope::Error> {
    let mut source = Shared::try_copy(b"abcdef").expect("shared bytes");
    let start = source.as_ref().as_ptr();
    let count = NonZero::<usize>::MIN.saturating_add(2);
    let sample = Tracker::begin();
    let selected = Input::from(&mut source).try_prefix::<6>(1, count)?;
    assert_eq!(selected.view().as_slice(), b"bc");
    selected.commit();
    sample.finish().assert_idle();
    assert_eq!(source.as_ref(), b"def");
    assert_eq!(source.as_ref().as_ptr(), start.wrapping_add(3));

    let _prefix = Input::from(&mut source).try_prefix::<6>(0, NonZero::<usize>::MIN)?;
    assert_eq!(source.as_ref(), b"def");
    let error = Input::from(&mut source).try_prefix::<6>(0, count.saturating_add(1));
    assert!(matches!(error, Err(scope::Error::Range(e))
        if (e.start(), e.end(), e.len()) == (0, 4, 3)));
    assert_eq!(source.as_ref(), b"def");

    let header = Input::from(&mut source).try_prefix::<6>(count.get(), count)?;
    assert!(header.view().is_empty());
    assert_eq!(header.left(), 0);
    assert!(header.commit().is_empty());
    Ok(())
}

#[test]
fn reports_overflow() {
    use Overflow::{Logical, Owners, Resident};

    let left = usize::MAX;
    let right = 1;
    for ((logical, resident, owners), (bytes, cost, count), error) in [
        ((left, 3, 5), (right, 7, 11), Logical { left, right }),
        ((2, left, 5), (3, right, 11), Resident { left, right }),
        ((2, 3, left), (5, 7, right), Owners { left, right }),
    ] {
        let base = Charge::from_commit(logical, resident, owners);
        let added = Charge::from_commit(bytes, cost, count);
        assert_eq!(base.try_add(added), Err(error));
    }
}

#[test]
fn projects_retained() -> Result<(), &'static str> {
    let owned = Shared::try_copy(b"owned").map_err(|_| "owner")?;
    let resident = owned.resident();
    let retained = owned.try_clone().map_err(|_| "alias")?;
    let mut chain: Option<Data<'_>> = Data::new(owned.into());
    let borrowed = b"borrowed".as_slice();
    for owner in [borrowed.into(), retained.into()] {
        let part = Data::new(owner).ok_or("empty segment")?;
        Data::try_extend(&mut chain, part).map_err(|_| "append")?;
    }
    let single = Charge::from_commit(5, resident, 1);
    for (bytes, charge) in [
        (
            b"owned".as_slice(),
            Charge::from_commit(10, resident * 2, 2),
        ),
        (borrowed, single),
        (b"owned".as_slice(), single),
    ] {
        let owner = chain.as_ref().ok_or("front")?;
        assert_eq!(*owner.write_charge(&mut MaybeUninit::uninit()), charge);
        assert_eq!(owner.front().as_ref(), bytes);
        // SAFETY: the unchanged front above has exactly this length; no sum is retained.
        unsafe { Data::pop_front::<0>(&mut chain, bytes.len(), []) };
    }
    assert!(chain.is_none());
    Ok(())
}

#[test]
fn joins_retained_chains() -> Result<(), &'static str> {
    use o3::buffer::{hold::raw::Set, resident};
    use std::ptr;

    let bytes = b"abcd_efg";
    let page = Shared::<resident::State<'_>>::from(bytes.as_slice());
    let mut right = Set::try_new(page, &[(3u16, 4), (5, 6)], 2)
        .map_err(|_| "ranges")?
        .try_retain()
        .map_err(|_| "retention")?;
    let mut left = None;
    for (chain, suffix) in [(&mut left, &bytes[..3]), (&mut right, &bytes[6..])] {
        for byte in suffix.chunks(1) {
            let part = Data::new(byte.into()).ok_or("empty segment")?;
            Data::try_extend(chain, part).map_err(|_| "append")?;
        }
    }
    Data::try_extend(&mut left, right.ok_or("range chain")?).map_err(|_| "join")?;
    let joined = left.as_ref().ok_or("joined chain")?;
    let (_, spans, nodes) = joined.measure::<false>();
    assert_eq!((spans.get(), nodes.get()), (7, 6));
    let actual = joined.into_iter().flatten().map(ptr::from_ref);
    let expected = bytes
        .iter()
        .filter(|byte| **byte != b'_')
        .map(ptr::from_ref);
    assert!(actual.eq(expected));
    Ok(())
}
