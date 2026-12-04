pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero};

use common::{
    alloc::system::{Activity, Tracker},
    buffer::Counted,
};
use o3::buffer::{
    self, Residency as _,
    hold::{Charge, Overflow},
    segments, storage,
    write::consume::scope,
};

#[test]
fn validates_at_source() {
    let mut source = Counted {
        bytes: *b"abc",
        reads: Cell::new(Some(0)),
    };
    let result = buffer::View::new(&source).try_get(0..4);
    let error = result.err().expect("the observed range exceeds the source");
    assert_eq!((error.start(), error.end(), error.len()), (0, 4, 3));
    assert_eq!(source.reads.get(), Some(1));
    let plan = buffer::View::new(&source)
        .try_get(0..3)
        .expect("the complete source must be admitted");
    assert_eq!(source.reads.get(), Some(2));
    assert_eq!(plan.as_slice(), b"abc");
    assert_eq!(plan.as_slice().as_ptr(), source.bytes.as_ptr());
    let (split, activity) = Tracker::activity(|| plan.try_split::<2>());
    assert!(activity == Activity::default());
    let (head, tail) = split.expect("the two-byte header fits");
    assert_eq!(head, b"ab");
    assert_eq!(head.as_ptr(), source.bytes.as_ptr());
    assert_eq!(tail.as_slice(), b"c");
    let cause = tail
        .try_split::<2>()
        .err()
        .expect("the one-byte remainder cannot contain two bytes");
    assert_eq!(
        cause.into_parts(),
        (NonZero::<usize>::MIN.saturating_add(1), 1)
    );
    assert_eq!(head, b"ab");
    assert_eq!(source.reads.get(), Some(2));
    let count = NonZero::<usize>::MIN.saturating_add(2);
    assert!(matches!(
        buffer::raw::Input::from(&mut source).try_prefix::<2>(usize::MAX, count),
        Err(scope::Error::Maximum { count: observed, maximum: 2 }) if observed == count
    ));
    let error = buffer::raw::Input::from(&mut source)
        .try_prefix::<3>(4, count)
        .err()
        .expect("the payload range is reversed");
    assert!(matches!(error, scope::Error::Range(error)
        if (error.start(), error.end(), error.len()) == (4, 3, 3)));
    assert_eq!(source.reads.get(), Some(3));
    let pointer = source.bytes.as_ptr();
    {
        let selected = buffer::raw::Input::from(&mut source)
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
fn consume_own_prefix() {
    let mut source = storage::Shared::try_copy(b"abcdef").expect("source allocation");
    let start = source.as_ref().as_ptr();
    let (result, activity) = Tracker::activity(|| {
        let selected = buffer::raw::Input::from(&mut source)
            .try_prefix::<6>(1, NonZero::<usize>::MIN.saturating_add(2))?;
        assert_eq!(selected.view().as_slice(), b"bc");
        selected.commit();
        Ok::<_, scope::Error>(())
    });
    result.as_ref().expect("required fixture outcome");
    assert!(activity == Activity::default());
    assert_eq!(source.as_ref(), b"def");
    assert_eq!(source.as_ref().as_ptr(), start.wrapping_add(3));

    {
        let admitted =
            buffer::raw::Input::from(&mut source).try_prefix::<6>(0, NonZero::<usize>::MIN);
        admitted.as_ref().expect("required fixture outcome");
    }
    assert_eq!(source.as_ref(), b"def");
    let rejected = buffer::raw::Input::from(&mut source)
        .try_prefix::<6>(0, NonZero::<usize>::MIN.saturating_add(3))
        .err();
    assert!(matches!(rejected, Some(scope::Error::Range(error))
        if (error.start(), error.end(), error.len()) == (0, 4, 3)));
    assert_eq!(source.as_ref(), b"def");
}

#[test]
fn consume_keeps_source() {
    use buffer::write::consume::Consume as _;

    let source = storage::Shared::try_copy(b"abcdef").expect("shared source allocation");
    let mut view = buffer::View::new(&source)
        .try_get(1..5)
        .expect("the middle four bytes fit");
    let ((), activity) = Tracker::activity(|| {
        view.try_consume(1)
            .expect("one byte fits the selected view");
        let result = view.try_consume(usize::MAX);
        assert!(matches!(result, Err(error) if
            error.into_parts() == (NonZero::<usize>::MAX, 3)
        ));
        assert_eq!(view.as_slice(), b"cde");
        assert_eq!(view.as_slice().as_ptr(), source.as_ref()[2..].as_ptr());
        view.try_consume(0).expect("an empty prefix always fits");
        assert_eq!(view.consume_max(usize::MAX), 3);
        view.try_consume(0)
            .expect("an empty view admits an empty prefix");
        assert!(view.is_empty());
    });
    assert!(activity == Activity::default());
    assert_eq!(source.as_ref(), b"abcdef");
}

#[test]
fn reports_overflow() {
    let logical = Charge::from_commit(usize::MAX, 3, 5);
    assert!(
        logical.try_add(Charge::from_commit(1, 7, 11))
            == Err(Overflow::Logical {
                left: usize::MAX,
                right: 1,
            })
    );

    let resident = Charge::from_commit(2, usize::MAX, 5);
    assert!(
        resident.try_add(Charge::from_commit(3, 1, 11))
            == Err(Overflow::Resident {
                left: usize::MAX,
                right: 1,
            })
    );

    let owners = Charge::from_commit(2, 3, usize::MAX);
    assert!(
        owners.try_add(Charge::from_commit(5, 7, 1))
            == Err(Overflow::Owners {
                left: usize::MAX,
                right: 1,
            })
    );
}

#[test]
fn projects_retained() -> Result<(), &'static str> {
    use o3::buffer::resident;

    let owned = storage::Shared::try_copy(b"owned").map_err(|_| "owner")?;
    let resident = owned.resident();
    let retained =
        storage::Shared::<resident::State<'_>>::from(owned.try_clone().map_err(|_| "alias")?);
    let mut chain: Option<segments::raw::Data<'_>> =
        segments::raw::Data::new(storage::Shared::<resident::State<'_>>::from(owned));
    segments::raw::Data::try_extend(
        &mut chain,
        segments::raw::Data::new(storage::Shared::<resident::State<'_>>::from(
            b"borrowed".as_slice(),
        ))
        .ok_or("borrowed data")?,
    )
    .map_err(|_| "borrowed part")?;
    segments::raw::Data::try_extend(
        &mut chain,
        segments::raw::Data::new(retained).ok_or("retained data")?,
    )
    .map_err(|_| "retained part")?;
    assert_eq!(
        chain.as_ref().ok_or("chain")?.charge(),
        Charge::from_commit(10, resident * 2, 2)
    );
    for (bytes, left) in [
        (b"owned".as_slice(), Charge::from_commit(5, resident, 1)),
        (b"borrowed".as_slice(), Charge::from_commit(5, resident, 1)),
        (b"owned".as_slice(), Charge::default()),
    ] {
        assert_eq!(chain.as_ref().ok_or("front")?.front().as_ref(), bytes);
        // SAFETY: the unchanged front above has exactly this length; no sum is retained.
        unsafe { segments::raw::Data::pop_front::<0>(&mut chain, bytes.len(), []) };
        match chain.as_ref() {
            Some(owner) => assert_eq!(owner.charge(), left),
            None => assert_eq!(left, Charge::default()),
        }
    }
    assert!(chain.is_none());
    Ok(())
}

#[test]
fn joins_retained_chains() -> Result<(), &'static str> {
    use o3::buffer::{hold::raw::Set, resident, segments::raw::Data};
    use std::ptr;

    let bytes = b"abcd_efg";
    let page = storage::Shared::<resident::State<'_>>::from(bytes.as_slice());
    let mut right = Set::try_new(page, &[(3u16, 4), (5, 6)], 2)
        .map_err(|_| "ranges")?
        .try_retain()
        .map_err(|_| "retention")?;
    let mut left = None;
    for (chain, suffix) in [(&mut left, &bytes[..3]), (&mut right, &bytes[6..])] {
        for byte in suffix.chunks(1) {
            let part = Data::new(storage::Shared::<resident::State<'_>>::from(byte))
                .ok_or("empty segment")?;
            Data::try_extend(chain, part).map_err(|_| "append")?;
        }
    }
    Data::try_extend(&mut left, right.ok_or("range chain")?).map_err(|_| "join")?;
    let joined = left.as_ref().ok_or("joined chain")?;
    let actual = joined.into_iter().flatten().map(ptr::from_ref);
    let expected = bytes
        .iter()
        .filter(|byte| **byte != b'_')
        .map(ptr::from_ref);
    assert!(actual.eq(expected));
    Ok(())
}
