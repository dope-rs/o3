pub mod common;

use std::{mem::MaybeUninit, num::NonZero, ops::ControlFlow};

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::buffer::{
    self, Residency as _, hold,
    raw::{Chunks as _, Scatter as _},
    resident,
    segments::{self, raw::Data, scatter},
    storage,
};
use o3::mem::slot::raw::Vacant;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_one_backing() -> Result<(), &'static str> {
    let page = storage::Shared::try_copy(b"_abcdef_").map_err(|_| "page")?;
    let address = page.as_ref().as_ptr();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let plan = hold::raw::Set::try_new(&page, &spans, 5).map_err(|_| "ranges")?;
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
        *source.write_charge(&mut MaybeUninit::uninit()),
        buffer::hold::Charge::from_commit(5, page.resident(), 1)
    );
    assert!(source.into_iter().eq([b"ab".as_slice(), b"cd", b"f"]));
    assert!(source.chunks().eq([b"abcd".as_slice(), b"f"]));
    assert!(source.into_iter().map(|s| s.as_ptr()).eq([
        address.wrapping_add(1),
        address.wrapping_add(3),
        address.wrapping_add(6),
    ]));
    drop(page);
    assert!(source.into_iter().flatten().eq(b"abcdf"));
    for expected in [b"cdf".as_slice(), b"f"] {
        // SAFETY: the unchanged front is the original two-byte span; no sum is retained.
        assert_eq!(
            Tracker::counts(|| unsafe { Data::pop_front::<0>(&mut retained, 2, []) }).1,
            [0, 0]
        );
        let source = retained.as_ref().ok_or("remaining ranges")?;
        assert!(source.into_iter().flatten().eq(expected));
        assert_eq!(
            *source.write_charge(&mut MaybeUninit::uninit()),
            buffer::hold::Charge::from_commit(expected.len(), 8, 1)
        );
    }
    // SAFETY: only the original one-byte final span remains; no sum is retained.
    assert_eq!(
        Tracker::counts(|| unsafe { Data::pop_front::<0>(&mut retained, 1, []) }).1,
        [0, 2]
    );
    assert!(retained.is_none());
    Ok(())
}

#[test]
fn retains_after_rejection() -> Result<(), &'static str> {
    let source = storage::Shared::try_copy(b"head_ab__cde_tail").map_err(|_| "page")?;
    let owner: storage::Shared<resident::State<'_>> = source.into();
    let address = owner.as_ref().as_ptr();
    let spans = [(5u16, 7), (9, 12)];
    let plan = hold::raw::Set::try_new(owner, &spans, 5).map_err(|_| "owned ranges")?;
    let rejected = Tracker::fail_after(0, || plan.try_retain())
        .err()
        .ok_or("metadata failure")?;
    let (owner, error) = rejected.into_parts();
    assert!(matches!(error, o3::alloc::Error::Exhausted));
    assert_eq!(owner.as_ref().as_ptr(), address);
    assert_eq!(owner.as_ref(), b"head_ab__cde_tail");
    let expected = hold::Charge::from_commit(5, owner.resident(), 1);
    let retained = hold::raw::Set::try_new(owner, &spans, 5)
        .map_err(|_| "retry ranges")?
        .try_retain()
        .map_err(|_| "retry owner")?
        .ok_or("nonempty retry")?;
    assert!((&retained).into_iter().flatten().eq(b"abcde"));
    let mut total = hold::Charge::default();
    let ((), activity) = Tracker::counts(|| {
        let mut place = MaybeUninit::uninit();
        // SAFETY: this sole live owner contributes exactly its admitted charge to an empty total.
        unsafe { Data::release(Vacant::new(&mut place).insert(retained), &mut total) };
    });
    assert_eq!(total, expected);
    assert_eq!(activity, [0, 2]);
    Ok(())
}

#[test]
fn moves_inline() -> Result<(), &'static str> {
    for (spans, expected) in [
        (&[][..], b"".as_slice()),
        (&[(1u16, 3)][..], b"ab".as_slice()),
    ] {
        let owner: storage::Shared<resident::State<'_>> = storage::Shared::try_copy(b"_ab_")
            .map_err(|_| "page")?
            .into();
        let address = owner.as_ref().as_ptr();
        let plan = hold::raw::Set::try_new(owner, spans, expected.len()).map_err(|_| "ranges")?;
        assert_eq!(plan.contiguous(), Some(expected));
        let (retained, counts) = Tracker::counts(|| Tracker::fail_after(0, || plan.try_retain()));
        let retained = retained.map_err(|_| "terminal")?;
        assert_eq!(counts, [0, usize::from(spans.is_empty())]);
        match retained.as_ref() {
            Some(source) => {
                assert_eq!(source.contiguous(), Some(expected));
                assert_eq!(source.front().as_ref().as_ptr(), address.wrapping_add(1));
                // SAFETY: the selected two-byte range is unchanged and offset one is inside it.
                let cursor = unsafe { source.resume(&mut scatter::raw::Position::new(), 1) };
                assert_eq!(cursor.remaining(), 1);
                assert_eq!(cursor.chunk(), b"b");
                assert_eq!(cursor.chunk().as_ptr(), address.wrapping_add(2));
            }
            None => assert!(expected.is_empty()),
        }
        let mut copy = segments::raw::Normalize::from(retained);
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
        assert_eq!(done.as_ref(), expected);
        if !expected.is_empty() {
            assert_eq!(done.as_ref().as_ptr(), address.wrapping_add(1));
        }
    }
    Ok(())
}

#[test]
fn returns_rejected_owner() -> Result<(), &'static str> {
    let first: storage::Shared<resident::State<'_>> = storage::Shared::try_copy(b"first")
        .map_err(|_| "first")?
        .into();
    let second: storage::Shared<resident::State<'_>> = storage::Shared::try_copy(b"second")
        .map_err(|_| "second")?
        .into();
    let pointers = [first.as_ref().as_ptr(), second.as_ref().as_ptr()];
    let mut source: Option<Data<'_>> = Some(Data::new(first).ok_or("first data")?);
    let second = Data::new(second).ok_or("second data")?;
    let (result, counts) =
        Tracker::counts(|| Tracker::fail_after(0, || Data::try_extend(&mut source, second)));
    let rejected = result.err().ok_or("metadata failure")?;
    let (second, cause) = rejected.into_parts();
    assert!(matches!(
        cause,
        segments::assembly::Error::Metadata(o3::alloc::Error::Exhausted)
    ));
    assert_eq!(counts, [0, 0]);
    let first = source.as_ref().ok_or("retained first")?;
    assert_eq!(first.front().as_ref().as_ptr(), pointers[0]);
    assert_eq!(second.front().as_ref().as_ptr(), pointers[1]);
    assert_eq!(first.contiguous(), Some(b"first".as_slice()));
    Data::try_extend(&mut source, second).map_err(|_| "append retry")?;
    for (bytes, pointer) in [b"first".as_slice(), b"second"].into_iter().zip(pointers) {
        let Some(segments::raw::Part::Contiguous(owner)) = segments::raw::Part::next(&mut source)
        else {
            return Err("joined owner");
        };
        assert_eq!((owner.as_ref(), owner.as_ref().as_ptr()), (bytes, pointer));
    }
    assert!(source.is_none());
    Ok(())
}

#[test]
fn extends_live_descriptor() {
    use o3::depot::capacity::Shortage;
    use segments::raw::{Header, Key};

    let pool = Header::try_new(segments::Plan {
        segments: 6,
        chains: 1,
    })
    .expect("pool");
    let [mut chain, mut single] = [Key::EMPTY, Key::EMPTY];
    for (key, bytes) in [(&mut chain, b"abcd".as_slice()), (&mut single, b"e")] {
        for byte in bytes.chunks(1) {
            let owner =
                storage::NonEmpty::try_new(storage::Shared::<resident::State<'_>>::from(byte))
                    .expect("byte owner");
            // SAFETY: these are separate final keys in this pool and no loan survives.
            unsafe { key.try_insert(pool.get(), owner) }.expect("append");
        }
    }
    let owner = storage::NonEmpty::try_new(storage::Shared::<resident::State<'_>>::from(
        b"f".as_slice(),
    ))
    .expect("byte owner");
    // SAFETY: single still solely owns its original node.
    let Err(rejected) = (unsafe { single.try_insert(pool.get(), owner) }) else {
        unreachable!("capacity")
    };
    let (owner, error) = rejected.into_parts();
    assert_eq!(
        error,
        segments::Error::ChainCapacity(Shortage {
            requested: NonZero::<usize>::MIN,
            available: 0,
        })
    );
    // SAFETY: both cuts hold the sole partition and no byte loans remain.
    let mut data = unsafe { chain.try_take(pool.get(), 4) }
        .expect("take full partition")
        .expect("nonempty partition");
    let cut = unsafe { data.cut::<0>(NonZero::<usize>::MIN.saturating_add(1)) };
    assert_eq!(cut.write(&mut MaybeUninit::uninit()), Err(error));
    unsafe { chain.try_append::<0, _>(pool.get(), data) }.expect("restore original partition");

    // SAFETY: chain solely owns its restored partition and no byte loans remain.
    let mut prefix = unsafe { chain.try_take(pool.get(), 3) }
        .expect("reuse the descriptor for the prefix")
        .expect("nonempty prefix");
    let mut head = MaybeUninit::uninit();
    // SAFETY: the three-byte prefix owns its pooled partition, and two bytes form a proper cut.
    unsafe { prefix.cut::<0>(NonZero::<usize>::MIN.saturating_add(1)) }
        .write(&mut head)
        .expect("reuse the descriptor for the cut");
    let head = unsafe { head.assume_init() };
    assert!((&head).into_iter().flatten().eq(b"ab"));
    assert_eq!(prefix.contiguous(), Some(b"c".as_slice()));
    assert_eq!(
        unsafe { pool.get().contiguous(&chain) },
        Some(b"d".as_slice())
    );
    drop(head);
    unsafe { chain.clear(pool.get()) };
    // SAFETY: the failed admission preserved single and its separate source owner.
    unsafe { single.try_insert(pool.get(), owner) }.expect("retry");
    assert_eq!(unsafe { pool.get().len(&single) }, 2);
    let data = unsafe { single.try_take(pool.get(), 2) }
        .expect("take both runs")
        .expect("nonempty partition");
    assert!((&data).into_iter().flatten().eq(b"ef"));
    drop(data);
    assert!(pool.get().available() == pool.get().capacity());
}

#[test]
fn preserves_cursor() -> Result<(), &'static str> {
    let page: storage::Shared<resident::State<'_>> = storage::Shared::try_copy(b"_abcdef_")
        .map_err(|_| "page")?
        .into();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let mut source = hold::raw::Set::try_new(page, &spans, 5)
        .map_err(|_| "ranges")?
        .try_retain()
        .map_err(|_| "retained")?;
    for suffix in [b"g", b"h"] {
        let part = Data::new(suffix.as_slice().into()).ok_or("static suffix")?;
        Data::try_extend(&mut source, part).map_err(|_| "mixed")?;
    }
    let whole = b"abcdfgh";
    let input = source.as_ref().ok_or("mixed source")?;
    for offset in 0..=whole.len() {
        for limit in [1, 2, 5, usize::MAX] {
            Tracker::assert_idle(|| {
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
        }
    }
    let mut position = scatter::raw::Position::new();
    for offset in [0, 3, 5, 2, 6, 4] {
        let moved = source;
        let input = moved.as_ref().ok_or("moved source")?;
        Tracker::assert_idle(|| {
            // SAFETY: this checkpoint belongs to the same moved source;
            // every offset is below its unchanged length.
            assert!(
                unsafe { input.resume(&mut position, offset) }
                    .flatten()
                    .eq(&whole[offset..])
            );
        });
        source = moved;
    }
    let mut removed = scatter::raw::Position::new();
    let input = source.as_ref().ok_or("retained source")?;
    // SAFETY: both positions refer to this unchanged retained source.
    unsafe {
        let _ = input.resume(&mut position, 4);
        let _ = input.resume(&mut removed, 1);
    }
    // SAFETY: the unchanged first logical span has length two; no sum is retained.
    unsafe { Data::pop_front::<0>(&mut source, 2, []) };
    let input = source.as_ref().ok_or("remaining source")?;
    // SAFETY: the complete first logical span was removed; all remaining
    // range identities, physical parts and bytes are unchanged.
    unsafe {
        let consumed = NonZero::<usize>::MIN.saturating_add(1);
        position.rebase(consumed);
        removed.rebase(consumed);
        assert!(input.resume(&mut position, 2).flatten().eq(b"fgh"));
        assert!(input.resume(&mut removed, 0).flatten().eq(b"cdfgh"));
    }
    for (bytes, count) in [(b"cdf".as_slice(), 2), (b"g", 1), (b"h", 0)] {
        let part = segments::raw::Part::next(&mut source).ok_or("physical part")?;
        assert!((&Data::from(part)).into_iter().flatten().eq(bytes));
        assert_eq!(source.as_ref().map_or(0, |rest| rest.count().get()), count);
    }
    Ok(())
}

#[test]
fn normalizes_bounded() -> Result<(), &'static str> {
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
            let mut copy = segments::raw::Normalize::from(source);
            let (failed, allocs) = Tracker::counts(|| {
                Tracker::fail_after(0, || {
                    copy.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY)
                })
            });
            assert!(matches!(failed, Err(storage::AllocError::Exhausted(_))));
            assert_eq!(allocs, [0, 0]);
            assert_eq!(budget.resident(), 6);
            let (first, allocs) = Tracker::count(|| {
                copy.try_step::<true>(NonZero::<usize>::MIN, &segments::Count::EMPTY)
            });
            assert!(matches!(first, Ok(ControlFlow::Continue(()))));
            assert_eq!(allocs, 1);
            assert_eq!(budget.resident(), 6);
            assert!(matches!(
                copy.try_step::<true>(
                    NonZero::<usize>::MIN.saturating_add(1),
                    &segments::Count::EMPTY
                ),
                Ok(ControlFlow::Continue(()))
            ));
            assert_eq!(budget.resident(), 3);
            let (done, allocs) = Tracker::count(|| {
                copy.try_step::<true>(
                    NonZero::<usize>::MIN.saturating_add(2),
                    &segments::Count::EMPTY,
                )
            });
            let output = done
                .map_err(|_| "completion")?
                .break_value()
                .ok_or("complete")?;
            assert_eq!(allocs, 0);
            assert_eq!(output.as_ref(), b"abcdef");
            assert_eq!(budget.resident(), 0);
            let owner = resident::Exact::try_copy(&budget, b"_ab_cd")
                .map_err(|_| "cancel source")?
                .into_shared();
            let spans = [(1u16, 3), (4, 6)];
            let source = hold::raw::Set::try_new(owner, &spans, 4)
                .map_err(|_| "cancel ranges")?
                .try_retain()
                .map_err(|_| "cancel owner")?;
            let mut pending = segments::raw::Normalize::from(source);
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
