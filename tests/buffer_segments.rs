pub mod common;

use std::{num::NonZero, ops::ControlFlow};

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::buffer::{
    self, Residency as _,
    hold::ranges,
    raw::{Chunks as _, Scatter as _},
    resident,
    segments::{self, Data},
    storage,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn compact_ranges_keep_one_backing() -> Result<(), &'static str> {
    let page = storage::Shared::try_copy(b"_abcdef_").map_err(|_| "page")?;
    let address = page.as_ptr();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let plan = ranges::Set::try_new(&page, &spans, 5).map_err(|_| "ranges")?;
    let direct = plan.get(1).ok_or("second range")?;
    let iterated = plan.iter().next().ok_or("first range")?;
    assert_eq!(direct.as_slice().as_ptr(), address.wrapping_add(3));
    assert_eq!(iterated.as_slice().as_ptr(), address.wrapping_add(1));
    assert_eq!(plan.contiguous(), None);
    let (retained, counts) = Tracker::counts(|| plan.try_retain());
    let mut retained = retained.map_err(|_| "retained")?;
    assert_eq!(counts, [1, 0]);
    let source = retained.as_ref().ok_or("retained ranges")?;
    assert_eq!(source.count().get(), 3);
    assert_eq!(source.resident(), page.resident());
    assert_eq!(
        buffer::hold::Charge::from(source),
        buffer::hold::Charge::from_commit(5, page.resident(), 1)
    );
    assert!(source.segments().eq([b"ab".as_slice(), b"cd", b"f"]));
    assert!(source.runs().eq([b"abcd".as_slice(), b"f"]));
    assert!(source.segments().map(|s| s.as_ptr()).eq([
        address.wrapping_add(1),
        address.wrapping_add(3),
        address.wrapping_add(6),
    ]));
    drop(page);
    assert!(source.segments().flatten().eq(b"abcdf"));
    for expected in [b"cdf".as_slice(), b"f"] {
        // SAFETY: the unchanged front is the original two-byte span; no sum is retained.
        assert_eq!(
            Tracker::counts(|| unsafe {
                segments::source::raw::pop_front::<0>(&mut retained, 2, [])
            })
            .1,
            [0, 0]
        );
        let source = retained.as_ref().ok_or("remaining ranges")?;
        assert!(source.segments().flatten().eq(expected));
        assert_eq!(
            buffer::hold::Charge::from(source),
            buffer::hold::Charge::from_commit(expected.len(), 8, 1)
        );
    }
    // SAFETY: only the original one-byte final span remains; no sum is retained.
    assert_eq!(
        Tracker::counts(|| unsafe { segments::source::raw::pop_front::<0>(&mut retained, 1, []) })
            .1,
        [0, 2]
    );
    assert!(retained.is_none());
    Ok(())
}

#[test]
fn retains_after_rejection() -> Result<(), &'static str> {
    let source = storage::Shared::try_copy(b"head_ab__cde_tail").map_err(|_| "page")?;
    let owner: resident::Shared<'_> = source.into();
    let address = owner.as_ptr();
    let spans = [(5u16, 7), (9, 12)];
    let plan = ranges::Set::try_new(owner, &spans, 5).map_err(|_| "owned ranges")?;
    let rejected = Tracker::fail_after(0, || plan.try_retain())
        .err()
        .ok_or("metadata failure")?;
    let (owner, error) = rejected.into_parts();
    assert!(matches!(error, o3::alloc::Error::Exhausted));
    assert_eq!(owner.as_ptr(), address);
    assert_eq!(owner.as_slice(), b"head_ab__cde_tail");
    let retained = ranges::Set::try_new(owner, &spans, 5)
        .map_err(|_| "retry ranges")?
        .try_retain()
        .map_err(|_| "retry owner")?
        .ok_or("nonempty retry")?;
    assert!(retained.segments().flatten().eq(b"abcde"));
    Ok(())
}

#[test]
fn empty_and_single_move_without_metadata() -> Result<(), &'static str> {
    for (spans, expected) in [
        (&[][..], b"".as_slice()),
        (&[(1u16, 3)][..], b"ab".as_slice()),
    ] {
        let owner: resident::Shared<'_> = storage::Shared::try_copy(b"_ab_")
            .map_err(|_| "page")?
            .into();
        let address = owner.as_ptr();
        let plan = ranges::Set::try_new(owner, spans, expected.len()).map_err(|_| "ranges")?;
        assert_eq!(plan.contiguous(), Some(expected));
        let (retained, counts) = Tracker::counts(|| Tracker::fail_after(0, || plan.try_retain()));
        let retained = retained.map_err(|_| "terminal")?;
        assert_eq!(counts, [0, usize::from(spans.is_empty())]);
        match retained.as_ref() {
            Some(source) => {
                assert_eq!(source.contiguous(), Some(expected));
                assert_eq!(source.front().as_ref().as_ptr(), address.wrapping_add(1));
            }
            None => assert!(expected.is_empty()),
        }
        let mut copy = segments::Normalize::new(retained);
        let (done, activity) = Tracker::counts(|| {
            Tracker::fail_after(0, || {
                copy.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY)
            })
        });
        let done = done
            .map_err(|_| "direct normalize")?
            .break_value()
            .ok_or("direct completion")?;
        assert_eq!(activity, [0, 0]);
        assert_eq!(done.as_slice(), expected);
        if !expected.is_empty() {
            assert_eq!(done.as_ptr(), address.wrapping_add(1));
        }
    }
    Ok(())
}

#[test]
fn append_failure_returns_the_same_owner() -> Result<(), &'static str> {
    let first: resident::Shared<'_> = storage::Shared::try_copy(b"first")
        .map_err(|_| "first")?
        .into();
    let second: resident::Shared<'_> = storage::Shared::try_copy(b"second")
        .map_err(|_| "second")?
        .into();
    let addresses = [first.as_ptr(), second.as_ptr()];
    let mut source: Data<'_> = Data::new(first).ok_or("first data")?;
    let second = Data::new(second).ok_or("second data")?;
    let (result, counts) = Tracker::counts(|| Tracker::fail_after(0, || source.try_append(second)));
    let rejected = result.err().ok_or("metadata failure")?;
    let (second, cause) = rejected.into_parts();
    assert!(matches!(
        cause,
        segments::assembly::Error::Metadata(o3::alloc::Error::Exhausted)
    ));
    assert_eq!(counts, [0, 0]);
    assert_eq!(source.front().as_ref().as_ptr(), addresses[0]);
    assert_eq!(second.front().as_ref().as_ptr(), addresses[1]);
    assert_eq!(source.contiguous(), Some(b"first".as_slice()));
    source.try_append(second).map_err(|_| "append retry")?;
    assert!(source.segments().map(|s| s.as_ptr()).eq(addresses));
    assert!(source.segments().flatten().eq(b"firstsecond"));
    Ok(())
}

#[test]
fn native_cursor_preserves_ranges() -> Result<(), &'static str> {
    let page: resident::Shared<'_> = storage::Shared::try_copy(b"_abcdef_")
        .map_err(|_| "page")?
        .into();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let mut source = ranges::Set::try_new(page, &spans, 5)
        .map_err(|_| "ranges")?
        .try_retain()
        .map_err(|_| "retained")?;
    source
        .as_mut()
        .ok_or("retained ranges")?
        .try_append(Data::new(resident::Shared::from(b"gh".as_slice())).ok_or("static suffix")?)
        .map_err(|_| "mixed")?;
    let whole = b"abcdfgh";
    let input = source.as_ref().ok_or("mixed source")?;
    for offset in 0..=whole.len() {
        for limit in [1, 2, 5, usize::MAX] {
            let ((), activity) = Tracker::measure(|| {
                let mut cursor = input.chunks();
                let _ = cursor.take_bytes(offset).count();
                assert_eq!(cursor.remaining(), whole.len() - offset);
                assert!(
                    cursor
                        .take_bytes(limit)
                        .flat_map(|part| part.bytes().iter())
                        .eq(whole[offset..offset + limit.min(whole.len() - offset)].iter())
                );
            });
            assert_eq!(activity, [0; 4]);
        }
    }
    let mut position = segments::scatter::raw::Position::new();
    for offset in [0, 3, 5, 2, 6, 4] {
        let moved = source;
        let input = moved.as_ref().ok_or("moved source")?;
        let ((), activity) = Tracker::measure(|| {
            // SAFETY: this checkpoint belongs to the same moved source;
            // every offset is below its unchanged length.
            assert!(
                unsafe { input.resume(&mut position, offset) }
                    .flatten()
                    .eq(&whole[offset..])
            );
        });
        assert_eq!(activity, [0; 4]);
        source = moved;
    }
    let mut removed = segments::scatter::raw::Position::new();
    let input = source.as_ref().ok_or("retained source")?;
    // SAFETY: both positions refer to this unchanged retained source.
    unsafe {
        let _ = input.resume(&mut position, 4);
        let _ = input.resume(&mut removed, 1);
    }
    // SAFETY: the unchanged first logical span has length two; no sum is retained.
    unsafe { segments::source::raw::pop_front::<0>(&mut source, 2, []) };
    let input = source.as_ref().ok_or("remaining source")?;
    // SAFETY: the complete first logical span was removed; all remaining
    // range identities, physical parts and bytes are unchanged.
    unsafe {
        let consumed = NonZero::<usize>::MIN.saturating_add(1);
        position.rebase_prefix(consumed);
        removed.rebase_prefix(consumed);
        assert!(input.resume(&mut position, 2).flatten().eq(b"fgh"));
        assert!(input.resume(&mut removed, 0).flatten().eq(b"cdfgh"));
    }
    Ok(())
}

#[test]
fn normalization_releases_completed_inputs() -> Result<(), &'static str> {
    Capacity(6)
        .try_scope(|budget| -> Result<(), &'static str> {
            let first = resident::Exact::try_copy(&budget, b"abc")
                .map_err(|_| "first")?
                .into_shared();
            let second = resident::Exact::try_copy(&budget, b"def")
                .map_err(|_| "second")?
                .into_shared();
            let mut source: Option<Data<'_>> = Data::new(first);
            Data::try_extend(&mut source, Data::new(second).ok_or("second data")?)
                .map_err(|_| "mixed")?;
            assert_eq!(budget.resident(), 6);
            let mut copy = segments::Normalize::new(source);
            let (failed, allocations) = Tracker::counts(|| {
                Tracker::fail_after(0, || {
                    copy.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY)
                })
            });
            assert!(matches!(failed, Err(storage::AllocError::Exhausted(_))));
            assert_eq!(allocations, [0, 0]);
            assert_eq!(budget.resident(), 6);
            let (first, allocations) = Tracker::count(|| {
                copy.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY)
            });
            assert!(matches!(first, Ok(ControlFlow::Continue(()))));
            assert_eq!(allocations, 1);
            assert_eq!(budget.resident(), 6);
            assert!(matches!(
                copy.try_step::<true>(
                    NonZero::<usize>::MIN.saturating_add(1),
                    &segments::Count::EMPTY
                ),
                Ok(ControlFlow::Continue(()))
            ));
            assert_eq!(budget.resident(), 3);
            let (done, allocations) = Tracker::count(|| {
                copy.try_step::<true>(
                    NonZero::<usize>::MIN.saturating_add(2),
                    &segments::Count::EMPTY,
                )
            });
            let output = done
                .map_err(|_| "completion")?
                .break_value()
                .ok_or("complete")?;
            assert_eq!(allocations, 0);
            assert_eq!(output.as_slice(), b"abcdef");
            assert_eq!(budget.resident(), 0);
            let owner = resident::Exact::try_copy(&budget, b"_ab_cd")
                .map_err(|_| "cancel source")?
                .into_shared();
            let spans = [(1u16, 3), (4, 6)];
            let source = ranges::Set::try_new(owner, &spans, 4)
                .map_err(|_| "cancel ranges")?
                .try_retain()
                .map_err(|_| "cancel owner")?;
            let mut pending = segments::Normalize::new(source);
            assert!(matches!(
                pending.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY),
                Ok(ControlFlow::Continue(()))
            ));
            assert_eq!(budget.resident(), 6);
            assert_eq!(Tracker::counts(|| drop(pending)).1, [0, 3]);
            assert_eq!(budget.resident(), 0);
            Ok(())
        })
        .map_err(|_| "domain")?
}
