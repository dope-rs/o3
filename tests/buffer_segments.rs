pub mod common;

use std::{mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{domain::Capacity, scatter::Scatter},
};
use o3::buffer::{
    self, Residency as _, hold,
    raw::{Chunks as _, Cuttable, Scatter as _},
    resident,
    segments::{
        self, Count,
        raw::{Data, Normalize, Part},
        scatter,
    },
    storage::{self, alloc::Error::Allocation},
};
use o3::mem::slot::Vacant;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_one_backing() {
    let page = storage::Shared::try_copy(b"_abcdef_").expect("page");
    let address = page.as_ref().as_ptr();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let plan = hold::raw::Set::try_new(buffer::View::new(&page), &spans, 5).expect("ranges");
    let direct = plan.get(1).expect("second range");
    let iterated = plan.iter().next().expect("first range");
    assert_eq!(direct.as_slice().as_ptr(), address.wrapping_add(3));
    assert_eq!(iterated.as_slice().as_ptr(), address.wrapping_add(1));
    assert_eq!(plan.contiguous(), None);
    let (retained, counts) = Tracker::counts(|| plan.try_retain());
    let mut retained = retained.expect("retained");
    assert_eq!(counts, [1, 0]);
    let source = retained.as_ref().expect("retained ranges");
    assert_eq!(source.count().get(), 3);
    assert_eq!(source.resident(), page.resident());
    assert_eq!(
        *source.write_charge(&mut MaybeUninit::uninit()),
        hold::Charge::from_commit(5, page.resident(), 1)
    );
    assert!(source.into_iter().map(|s| (s, s.as_ptr())).eq([
        (b"ab".as_slice(), address.wrapping_add(1)),
        (b"cd", address.wrapping_add(3)),
        (b"f", address.wrapping_add(6)),
    ]));
    assert!(source.chunks().eq([b"abcd".as_slice(), b"f"]));
    drop(page);
    assert!(source.into_iter().flatten().eq(b"abcdf"));
    for (len, expected, freed) in [(2, b"cdf".as_slice(), 0), (2, b"f", 0), (1, b"", 2)] {
        // SAFETY: the original spans are removed in order with their exact lengths and no sum.
        let (_, counts) =
            Tracker::counts(|| unsafe { Data::pop_front::<0>(&mut retained, len, []) });
        assert_eq!(counts, [0, freed]);
        if expected.is_empty() {
            assert!(retained.is_none());
            continue;
        }
        let source = retained.as_mut().expect("remaining ranges");
        assert!(source.into_iter().flatten().eq(expected));
        assert_eq!(
            *source.write_charge(&mut MaybeUninit::uninit()),
            hold::Charge::from_commit(expected.len(), 8, 1)
        );
        if expected == b"cdf" {
            use segments::raw::View;

            let view = View::new(source, 0)
                .expect("first")
                .project(1..2)
                .expect("last byte")
                .project(0..1)
                .expect("nested");
            let byte = address.wrapping_add(4);
            let bytes = view.as_ref();
            assert_eq!(bytes, b"d");
            assert_eq!(bytes.as_ptr(), byte);
            let part = view.try_project().expect("retain").expect("part");
            let part = Data::from(part);
            assert_eq!(part.count().get(), 1);
            let bytes = part.contiguous().expect("contiguous");
            assert_eq!((bytes.as_ptr(), bytes.len()), (byte, 1));
            assert!(View::new(source, 0).expect("first").project(2..3).is_none());
            let empty = View::new(source, 0)
                .expect("first")
                .project(2..2)
                .expect("end");
            assert!(empty.as_ref().is_empty());
            assert!(matches!(empty.try_project(), Ok(None)));
        }
    }
}

#[test]
fn freezes_page() {
    use common::buffer::PageError;
    use o3::{base::Either, buffer::write::Sink as _};

    let bytes = b"_abcdef_";
    let mut page = storage::Owned::try_with(bytes.len()).expect("page");
    page.write_slice(bytes).expect("write");
    let first = page.as_ref().as_ptr().wrapping_add(1);
    let empty = hold::raw::Set::<_, u16>::try_new(&mut page, &[], 0).expect("empty");
    assert!(segments::raw::Selected::try_from(empty).is_err());
    let one = hold::raw::Set::try_new(&mut page, &[(1u16, 4)], 3).expect("range");
    let one = one.try_into().expect("one");
    let input = Tracker::fail_after(0, || Data::try_page::<_, PageError>(&mut None, one))
        .expect("singleton");
    let ((None, Either::Left(run)), (len, spans, nodes)) = input.into_parts() else {
        unreachable!("run")
    };
    assert_eq!((len.get(), spans.get(), nodes.get()), (3, 1, 1));
    assert_eq!(run.as_ref(), b"abc");
    assert_eq!(run.as_ref().as_ptr(), first);

    let mut source = Some(Data::from(run));
    let mut page = storage::Owned::try_with(bytes.len()).expect("page");
    page.write_slice(bytes).expect("write");
    let second = page.as_ref().as_ptr();
    let ranges = [(3u16, 6), (1, 4), (3, 6)];
    let many = hold::raw::Set::try_new(&mut page, &ranges, 9).expect("ranges");
    let many = many.try_into().expect("many");
    let failed = Tracker::fail_after(0, || Data::try_page::<_, PageError>(&mut source, many));
    assert!(matches!(
        failed,
        Err(PageError::Header(o3::alloc::Error::Exhausted))
    ));
    assert_eq!(page.as_ref(), bytes);
    assert_eq!(page.as_ref().as_ptr(), second);
    let prior = source.as_ref().expect("prior").front();
    assert_eq!(prior.as_ref(), b"abc");
    assert_eq!(prior.as_ref().as_ptr(), first);

    let many = hold::raw::Set::try_new(&mut page, &ranges, 9).expect("retry");
    let many = many.try_into().expect("many");
    let input = Data::try_page::<_, PageError>(&mut source, many).expect("join");
    let ((Some(_), Either::Right(group)), (len, spans, nodes)) = input.into_parts() else {
        unreachable!("group")
    };
    assert!(source.is_none());
    assert_eq!((len.get(), spans.get(), nodes.get()), (12, 4, 2));
    let (owner, selected) = group.into_parts();
    assert_eq!(owner.source().as_ref().as_ptr(), second);
    let (head, rest) = selected.split_first();
    assert!(std::ptr::eq(head, ranges.as_ptr()));
    assert_eq!(rest, &ranges[1..]);
}

#[test]
fn retains_after_rejection() {
    let source = storage::Shared::try_copy(b"head_ab__cde_tail").expect("page");
    let owner: storage::Shared<resident::State<'_>> = source.into();
    let address = owner.as_ref().as_ptr();
    let spans = [(5u16, 7), (9, 12)];
    let plan = hold::raw::Set::try_new(owner, &spans, 5).expect("owned ranges");
    let rejected = Tracker::fail_after(0, || plan.try_retain())
        .err()
        .expect("metadata failure");
    let (owner, error) = rejected.into_parts();
    assert!(matches!(error, o3::alloc::Error::Exhausted));
    assert_eq!(owner.as_ref().as_ptr(), address);
    assert_eq!(owner.as_ref(), b"head_ab__cde_tail");
    let expected = hold::Charge::from_commit(5, owner.resident(), 1);
    let retained = Scatter::ranges(owner, &spans, 5)
        .expect("retry")
        .expect("nonempty");
    assert!((&retained).into_iter().flatten().eq(b"abcde"));
    let mut total = hold::Charge::default();
    let ((), activity) = Tracker::counts(|| {
        let mut place = MaybeUninit::uninit();
        // SAFETY: this sole live owner contributes exactly its admitted charge to an empty total.
        unsafe { Data::release(Vacant::new(&mut place).insert(retained), &mut total) };
    });
    assert_eq!(total, expected);
    assert_eq!(activity, [0, 2]);
}

#[test]
fn moves_inline() {
    for (spans, expected) in [
        (&[][..], b"".as_slice()),
        (&[(1u16, 3)][..], b"ab".as_slice()),
    ] {
        let owner: storage::Shared<resident::State<'_>> =
            storage::Shared::try_copy(b"_ab_").expect("page").into();
        let address = owner.as_ref().as_ptr();
        let plan = hold::raw::Set::try_new(owner, spans, expected.len()).expect("ranges");
        assert_eq!(plan.contiguous(), Some(expected));
        let (retained, counts) = Tracker::counts(|| Tracker::fail_after(0, || plan.try_retain()));
        let retained = retained.expect("terminal");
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
        let mut copy = Normalize::from(retained);
        let done = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || {
                copy.try_step::<true>(NonZero::<usize>::MIN, &Count::EMPTY)
            })
        });
        let done = done
            .expect("direct normalize")
            .break_value()
            .expect("direct completion");
        assert_eq!(done.as_ref(), expected);
        if !expected.is_empty() {
            assert_eq!(done.as_ref().as_ptr(), address.wrapping_add(1));
        }
    }
}

#[test]
fn cuts_charged_contiguous() {
    let page = storage::Shared::try_copy(b"abcd").expect("page");
    let address = page.as_ref().as_ptr();
    let resident = page.resident();
    assert!(resident > 0);
    let mut data = Data::new(page.into()).expect("nonempty");
    let cut = Cuttable::from(&mut data)
        .cut_before::<1>(NonZero::new(2).expect("two"))
        .expect("strict");
    assert_eq!(cut.charges(), [hold::Charge::from_commit(2, resident, 1)]);
    assert_eq!(cut.split(), [hold::Charge::from_commit(0, resident, 1)]);
    assert_eq!(cut.released(), [hold::Charge::from_commit(2, 0, 0)]);
    let head = cut
        .write(Vacant::new(&mut MaybeUninit::uninit()))
        .expect("write")
        .into_inner();
    let suffix = data.contiguous().expect("suffix");
    assert_eq!(
        (suffix, suffix.as_ptr()),
        (b"cd".as_slice(), address.wrapping_add(2))
    );
    Cuttable::from(&mut data)
        .cut_before::<1>(NonZero::<usize>::MIN)
        .expect("strict")
        .discard();
    let prefix = head.contiguous().expect("prefix");
    let tail = data.contiguous().expect("tail");
    assert_eq!((prefix, prefix.as_ptr()), (b"ab".as_slice(), address));
    assert_eq!(
        (tail, tail.as_ptr()),
        (b"d".as_slice(), address.wrapping_add(3))
    );
}

#[test]
fn returns_rejected_owner() {
    let parts = [b"first".as_slice(), b"second"];
    let [first, second] = Scatter::copied(parts).expect("owned bytes");
    let pointers = [first.as_ref().as_ptr(), second.as_ref().as_ptr()];
    let mut source: Option<Data<'_>> = Some(Data::new(first.into()).expect("first data"));
    let second = Data::new(second.into()).expect("second data");
    let result =
        Tracker::assert_idle(|| Tracker::fail_after(0, || Data::try_extend(&mut source, second)));
    let (second, cause) = result.err().expect("metadata failure").into_parts();
    assert_eq!(
        cause,
        segments::assembly::Error::Metadata(o3::alloc::Error::Exhausted)
    );
    let first = source.as_ref().expect("retained first");
    assert_eq!(first.front().as_ref().as_ptr(), pointers[0]);
    assert_eq!(second.front().as_ref().as_ptr(), pointers[1]);
    assert_eq!(first.contiguous(), Some(b"first".as_slice()));
    Data::try_extend(&mut source, second).expect("append retry");
    for (bytes, pointer) in parts.into_iter().zip(pointers) {
        let Some(Part::Contiguous(owner)) = Part::next(&mut source) else {
            unreachable!("owner")
        };
        assert_eq!((owner.as_ref(), owner.as_ref().as_ptr()), (bytes, pointer));
        if let Some(second) = &source {
            let cursor = unsafe { second.resume(&mut scatter::raw::Position::new(), 1) };
            assert!(cursor.eq([b"econd".as_slice()]));
        }
    }
    assert!(source.is_none());
}

#[test]
fn absorbs() {
    use segments::{assembly::Error, raw::Lane};
    use std::ptr;

    let full = segments::Plan {
        segments: 0,
        chains: 0,
    };
    for (sizes, cut, needed) in [
        ([2, 5], 2, None),
        ([5, 3], 2, None),
        ([2, 3], 2, Some(3)),
        ([1, 4], 1, Some(1)),
        ([4, 1], 4, Some(1)),
    ] {
        let [first, last] = sizes
            .map(|segments| Scatter::metadata(segments, usize::from(segments > 1)).expect("pool"));
        let mut left = Lane::new(&first);
        let mut right = Lane::new(&last);
        let mut pointers = [ptr::null(); 5];
        for (index, byte) in b"abcde".chunks(1).enumerate() {
            let owner = storage::Shared::try_copy(byte).expect("byte");
            pointers[index] = owner.as_ref().as_ptr();
            let run = storage::NonEmpty::try_new(owner).expect("run");
            let lane = if index < cut { &mut left } else { &mut right };
            lane.try_push(run.into()).expect("push");
        }
        let mut target = left.try_take(0..cut).expect("left");
        let source = right.try_take(0..5 - cut).expect("right").expect("empty");
        let result = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || Data::try_extend(&mut target, source))
        });
        if let Some(needed) = needed {
            let (source, error) = result.err().expect("fresh reservation").into_parts();
            assert!(matches!(error, Error::Nodes {
                shortage,
                allocation: o3::alloc::Error::Exhausted,
            } if shortage.requested.get() == needed && shortage.available == 0));
            for pool in [&first, &last] {
                let space = pool.capacity();
                assert!(pool.available() == if space.segments == 1 { space } else { full });
            }
            let prior = target.as_ref().expect("original left");
            for (data, expected) in [(prior, &pointers[..cut]), (&source, &pointers[cut..])] {
                let actual = data.into_iter().map(|run| run.as_ptr());
                assert!(actual.eq(expected.iter().copied()));
            }
            let (retry, counts) = Tracker::counts(|| Data::try_extend(&mut target, source));
            retry.expect("retry");
            assert_eq!(counts, [1, 0]);
        } else {
            result.expect("absorb");
        }
        for (pool, size) in [(&first, sizes[0]), (&last, sizes[1])] {
            assert!(pool.available() == if size == 5 { full } else { pool.capacity() });
        }
        let data = target.as_ref().expect("joined");
        assert!(data.into_iter().flatten().eq(b"abcde"));
        assert!(data.into_iter().map(|run| run.as_ptr()).eq(pointers));
        drop(target);
        assert!(first.available() == first.capacity() && last.available() == last.capacity());
    }
}

#[test]
fn joins_plain() {
    use o3::mem::credit;
    use segments::raw::JoinError;
    use std::convert::Infallible;

    for segments in [2, 3] {
        let pool = Scatter::metadata(segments, 1).expect("pool");
        let [mut left, mut pair, end] =
            [b"a", b"b", b"c"].map(|part| Data::new(part.as_slice().into()));
        let end = end.expect("last run");
        Tracker::assert_idle(|| Data::try_join(&mut pair, end, &pool)).expect("inline pair");
        let pair = pair.expect("plain pair");
        let before = pool.available();
        assert_eq!((before.segments, before.chains), (segments - 2, 0));
        let result = Tracker::assert_idle(|| Data::try_join(&mut left, pair, &pool));
        if segments == 2 {
            let (mut pair, error) = result.err().expect("node shortage").into_parts();
            assert_eq!(
                error,
                JoinError::Segments(segments::Error::SegmentCap(credit::Error {
                    requested: NonZero::<usize>::MIN,
                    available: 0,
                }))
            );
            assert!(pool.available() == before);
            assert_eq!(
                left.as_ref().expect("left").contiguous(),
                Some(b"a".as_slice())
            );
            assert!((&pair).into_iter().flatten().eq(b"bc"));

            let foreign = Scatter::metadata(segments, 1).expect("pool");
            let mut empty: Option<Data<'_, (), Infallible>> = None;
            for target in [&mut empty, &mut left] {
                let (source, error) = Data::try_join(target, pair, &foreign)
                    .err()
                    .expect("foreign source")
                    .into_parts();
                assert_eq!(error, JoinError::Foreign);
                pair = source;
            }
            assert!(empty.is_none());
            Data::try_join(&mut empty, pair, &pool).expect("same pool");
            let (first, error) = Data::try_join(&mut empty, left.take().expect("first"), &foreign)
                .err()
                .expect("foreign target")
                .into_parts();
            assert_eq!(error, JoinError::Foreign);
            assert!(pool.available() == before && foreign.available() == foreign.capacity());

            let mut other = Some(first);
            let last = Data::new(b"d".as_slice().into()).expect("last");
            Data::try_join(&mut other, last, &foreign).expect("other pair");
            let (pair, error) = Data::try_join(&mut other, empty.expect("adopted"), &foreign)
                .err()
                .expect("foreign splice")
                .into_parts();
            assert_eq!(error, JoinError::Foreign);
            assert!((&pair).into_iter().flatten().eq(b"bc"));
            let other = other.expect("other");
            assert!((&other).into_iter().flatten().eq(b"ad"));
            drop(other);
            assert!(foreign.available() == foreign.capacity());
        } else {
            result.expect("prepend");
            let joined = left.as_ref().expect("joined");
            assert!(joined.into_iter().flatten().eq(b"abc"));
        }
        drop(left);
        assert!(pool.available() == pool.capacity());
    }
}

#[test]
fn promotes() {
    let page = b"abc_d";
    let [a, b, c, d] = [&page[..1], &page[1..2], &page[2..3], &page[4..]];
    for front in [false, true] {
        let mut plain = Data::new(a.into());
        Data::try_extend(&mut plain, Data::new(b.into()).expect("second")).expect("pair");
        let plain = plain.expect("plain");
        let ranges = Scatter::ranges(page.as_slice().into(), &[(2, 3), (4, 5)], 2)
            .expect("ranges")
            .expect("nonempty");
        let (mut target, source, order) = if front {
            (Some(ranges), plain, [c, d, a, b])
        } else {
            (Some(plain), ranges, [a, b, c, d])
        };
        let result = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || Data::try_extend(&mut target, source))
        });
        let (source, error) = result.err().expect("metadata failure").into_parts();
        assert_eq!(
            error,
            segments::assembly::Error::Metadata(o3::alloc::Error::Exhausted)
        );
        let expected = order.map(|span| (span, span.as_ptr()));
        let prior = target.as_ref().expect("target");
        assert_eq!((prior.count().get(), source.count().get()), (2, 2));
        let spans = prior.into_iter().chain(&source);
        assert!(spans.map(|s| (s, s.as_ptr())).eq(expected));
        let (retry, counts) = Tracker::counts(|| Data::try_extend(&mut target, source));
        retry.expect("promote");
        assert_eq!(counts, [1, 1]);
        let joined = target.as_ref().expect("joined");
        assert_eq!(joined.count().get(), 4);
        assert!(joined.into_iter().map(|s| (s, s.as_ptr())).eq(expected));
        assert_eq!(Tracker::counts(|| drop(target)).1, [0, 2]);
    }
}

#[test]
fn retains_last_header() {
    let plan = segments::Plan {
        segments: 0,
        chains: 0,
    };
    let root = segments::raw::Header::<u8>::try_new(plan).expect("empty pool");
    let last = root.try_hold().expect("retain header");
    drop(root);
    assert!(last.available() == plan);
}

#[test]
fn extends_live_descriptor() {
    use o3::mem::credit;

    let pool = Scatter::metadata(6, 1).expect("pool");
    let bytes = b"abcd";
    let mut chain = Scatter::lane(&pool, bytes.chunks(1).map(Into::into)).expect("chain");
    let mut single = Scatter::lane(&pool, [b"e".as_slice().into()]).expect("single");
    let Err(rejected) = single.try_push(b"f".into()) else {
        unreachable!("capacity")
    };
    let (owner, error) = rejected.into_parts();
    assert_eq!(
        error,
        segments::Error::ChainCap(credit::Error {
            requested: NonZero::<usize>::MIN,
            available: 0,
        })
    );
    assert_eq!(chain.try_take(0..2).err(), Some(error));
    let mut data = chain
        .try_take(0..4)
        .expect("take full partition")
        .expect("nonempty partition");
    let mut position = scatter::raw::Position::new();
    for (offset, expected) in [(1, b"bcd".as_slice()), (2, b"cd")] {
        let cursor = unsafe { data.resume(&mut position, offset) };
        assert_eq!(cursor.remaining(), expected.len());
        assert!(cursor.flatten().eq(expected));
    }
    let source = Cuttable::from(&mut data);
    let whole = source.whole();
    assert_eq!(source.source().front().as_ref(), b"a");
    assert!(source.cut_before::<0>(whole).is_none());
    let two = NonZero::<usize>::MIN.saturating_add(1);
    let cut = Cuttable::from(&mut data)
        .cut_before::<0>(two)
        .expect("strict");
    assert_eq!(
        cut.write(Vacant::new(&mut MaybeUninit::uninit())).err(),
        Some(error)
    );
    drop(data);
    for byte in bytes.as_chunks::<1>().0 {
        chain
            .try_push(byte.into())
            .expect("restore original partition");
    }

    let mut prefix = chain
        .try_take(0..3)
        .expect("reuse the descriptor for the prefix")
        .expect("nonempty prefix");
    let mut head = MaybeUninit::uninit();
    let head = Cuttable::from(&mut prefix)
        .cut_before::<0>(two)
        .expect("strict")
        .write(Vacant::new(&mut head))
        .expect("reuse the descriptor for the cut")
        .into_inner();
    assert!((&head).into_iter().flatten().eq(b"ab"));
    assert_eq!(prefix.contiguous(), Some(b"c".as_slice()));
    assert_eq!(chain.contiguous(), Some(b"d".as_slice()));
    drop(head);
    chain.clear();
    single.try_push(owner).expect("retry");
    assert_eq!(single.len(), 2);
    let mut data = single
        .try_take(0..2)
        .expect("take both runs")
        .expect("nonempty partition");
    assert!((&data).into_iter().flatten().eq(b"ef"));
    Cuttable::from(&mut data)
        .cut_before::<0>(NonZero::<usize>::MIN)
        .expect("strict")
        .discard();
    assert_eq!(data.contiguous(), Some(b"f".as_slice()));
    drop(data);
    assert!(pool.available() == pool.capacity());

    let pool = Scatter::metadata(2, 1).expect("pool");
    let mut chain = segments::raw::Lane::new(&pool);
    for run in [b"ab", b"cd"] {
        chain.try_push(run.into()).expect("append");
    }
    let mut data = chain
        .try_take(0..4)
        .expect("take both runs")
        .expect("nonempty partition");
    let cut = Cuttable::from(&mut data)
        .cut_before::<0>(NonZero::new(3).expect("three"))
        .expect("strict");
    assert!(cut.as_ref().into_iter().flatten().eq(b"abcd"));
    let head = cut
        .write(Vacant::new(&mut MaybeUninit::uninit()))
        .expect("reuse node and descriptor")
        .into_inner();
    assert!((&head).into_iter().flatten().eq(b"abc"));
    assert_eq!(data.contiguous(), Some(b"d".as_slice()));
    let free = pool.available();
    assert_eq!((free.segments, free.chains), (0, 0));
    drop((head, data));
    assert!(pool.available() == pool.capacity());
}

#[test]
fn preserves_cursor() {
    let page: storage::Shared<resident::State<'_>> =
        storage::Shared::try_copy(b"_abcdef_").expect("page").into();
    let spans = [(1u16, 3), (3, 5), (6, 7)];
    let backing = page.resident();
    let mut source = Scatter::ranges(page, &spans, 5).expect("retained");
    for suffix in [b"g", b"h"] {
        let part = Data::new(suffix.as_slice().into()).expect("static suffix");
        Data::try_extend(&mut source, part).expect("mixed");
    }
    let whole = b"abcdfgh";
    source = Tracker::assert_idle(|| {
        let tracked = scatter::raw::Retained::from(source.expect("mixed source"));
        let tail = tracked.cursor(4).expect("second run");
        assert_eq!(tail.remaining(), 3);
        assert!(tail.flatten().eq(b"fgh"));
        let moved = tracked;
        assert!(moved.cursor(whole.len()).is_none());
        let all = moved.cursor(0).expect("backward seek");
        assert_eq!(all.remaining(), whole.len());
        assert!(all.flatten().eq(whole));
        Some(moved.into_inner())
    });
    let input = source.as_ref().expect("mixed source");
    let mut slices = input.into_iter();
    let first = slices.next().expect("first slice");
    assert!(slices.by_ref().eq([b"cd".as_slice(), b"f", b"g", b"h"]));
    assert_eq!(slices.next(), None);
    assert_eq!(first, b"ab");
    assert_eq!(buffer::raw::Chunks::len(input), whole.len());
    for offset in 0..=whole.len() {
        for limit in [1, 2, 5, usize::MAX] {
            Tracker::assert_idle(|| {
                let mut cursor = input.chunks();
                let _ = cursor.take_bytes(offset).count();
                let rest = &whole[offset..];
                assert_eq!(cursor.remaining(), rest.len());
                let parts = cursor.take_bytes(limit);
                assert!(
                    parts
                        .flat_map(|part| part.bytes().iter())
                        .eq(rest.iter().take(limit))
                );
            });
        }
    }
    let mut position = scatter::raw::Position::new();
    for offset in [0, 3, 5, 2, 6, 4] {
        let moved = source;
        let input = moved.as_ref().expect("moved source");
        Tracker::assert_idle(|| {
            // SAFETY: this checkpoint belongs to the same moved source;
            // every offset is below its unchanged length.
            let cursor = unsafe { input.resume(&mut position, offset) };
            assert!(cursor.flatten().eq(&whole[offset..]));
        });
        source = moved;
    }
    let mut removed = scatter::raw::Position::new();
    let input = source.as_ref().expect("retained source");
    // SAFETY: both positions refer to this unchanged retained source.
    unsafe {
        let _ = input.resume(&mut position, 4);
        let _ = input.resume(&mut removed, 1);
    }
    // SAFETY: the unchanged first logical span has length two; no sum is retained.
    unsafe { Data::pop_front::<0>(&mut source, 2, []) };
    let input = source.as_ref().expect("remaining source");
    // SAFETY: the complete first logical span was removed; all remaining
    // range identities, physical parts and bytes are unchanged.
    unsafe {
        let consumed = NonZero::<usize>::MIN.saturating_add(1);
        position.rebase(consumed);
        removed.rebase(consumed);
        assert!(input.resume(&mut position, 2).flatten().eq(b"fgh"));
        assert!(input.resume(&mut removed, 0).flatten().eq(b"cdfgh"));
    }
    let mut mixed = None;
    for (bytes, count) in [(b"cdf".as_slice(), 2), (b"g", 1), (b"h", 0)] {
        let part = Part::next(&mut source).expect("physical part");
        let part = Data::from(part);
        assert!((&part).into_iter().flatten().eq(bytes));
        Data::try_extend(&mut mixed, part).expect("rejoin");
        let Some(rest) = &source else {
            assert_eq!(count, 0);
            continue;
        };
        assert_eq!(rest.count().get(), count);
        if count == 2 {
            let (resident, logical, nodes) = rest.measure::<true>();
            assert_eq!(
                (rest.len().get(), resident, logical.get(), nodes.get()),
                (2, 0, 2, 2)
            );
        } else {
            assert!(rest.chunks().eq([b"h".as_slice()]));
        }
    }
    let mut charge = hold::Charge::default();
    for (len, owners, bytes) in [(2, 0, b"fgh".as_slice()), (1, 1, b"gh")] {
        let resident = if owners == 0 { 0 } else { backing };
        let expected = hold::Charge::from_commit(5 - bytes.len(), resident, owners);
        let released = unsafe { Data::pop_front(&mut mixed, len, [&mut charge]) };
        assert_eq!((released, charge), (resident, expected));
        let rest = mixed.as_ref().expect("remaining suffix");
        let (held, logical, nodes) = rest.measure::<true>();
        let count = bytes.len() as u32;
        assert_eq!(
            (held, logical.get(), nodes.get()),
            (backing - resident, count, count)
        );
        assert_eq!(rest.len().get(), bytes.len());
        assert!(rest.into_iter().eq(bytes.chunks(1)));
    }
}

#[test]
fn joins_ranges() {
    use std::ptr;

    Capacity(6).scope(|budget| {
        let budget = budget.any();
        let mut source = None;
        let mut pages = [ptr::null(); 2];
        for (address, bytes) in pages.iter_mut().zip([b"a_b", b"c_d"]) {
            let page = resident::Exact::try_slices(budget, [bytes])
                .expect("page")
                .into_shared();
            *address = page.as_ref().as_ptr();
            let part = Scatter::ranges(page, &[(0, 1), (2, 3)], 2)
                .expect("ranges")
                .expect("nonempty");
            Data::try_extend(&mut source, part).expect("join");
        }
        let joined = source.expect("joined");
        let (held, spans, nodes) = joined.measure::<true>();
        assert_eq!((held, spans.get(), nodes.get()), (6, 4, 2));
        let expected = pages.into_iter().flat_map(|p| [p, p.wrapping_add(2)]);
        assert!((&joined).into_iter().map(|s| s.as_ptr()).eq(expected));
        drop(joined);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn normalizes_bounded() {
    Capacity(6).scope(|budget| {
        let budget = budget.any();
        let first = resident::Exact::try_slices(budget, [b"abc"])
            .expect("first")
            .into_shared();
        let second = resident::Exact::try_slices(budget, [b"def"])
            .expect("second")
            .into_shared();
        let mut source: Option<Data<'_>> = Data::new(first);
        Data::try_extend(&mut source, Data::new(second).expect("second data")).expect("mixed");
        assert_eq!(budget.resident(), 6);
        let mut copy = Normalize::from(source);
        let one = NonZero::<usize>::MIN;
        let failed = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || copy.try_step::<true>(one, &Count::EMPTY))
        });
        assert!(matches!(
            failed,
            Err(storage::AllocError::Alloc(Allocation(_)))
        ));
        assert_eq!(budget.resident(), 6);
        for (limit, held, expected) in [(1, 6, 1), (2, 3, 0)] {
            let limit = NonZero::new(limit).expect("limit");
            let (step, allocs) = Tracker::count(|| copy.try_step::<true>(limit, &Count::EMPTY));
            assert_eq!((allocs, budget.resident()), (expected, held));
            assert!(step.expect("plain step").is_continue());
        }
        let (done, allocs) =
            Tracker::count(|| copy.try_step::<true>(one.saturating_add(2), &Count::EMPTY));
        let output = done.expect("completion").break_value().expect("complete");
        assert_eq!((allocs, budget.resident()), (0, 0));
        assert_eq!(output.as_ref(), b"abcdef");

        for suffix in [None, Some(b"ef".as_slice())] {
            let page = resident::Exact::try_slices(budget, [b"_ab_cd"])
                .expect("page")
                .into_shared();
            let mut source = Scatter::ranges(page, &[(1, 3), (4, 6)], 4).expect("ranges");
            let Some(suffix) = suffix else {
                let mut pending = Normalize::from(source);
                let step = pending.try_step::<true>(one, &Count::EMPTY);
                assert!(step.expect("partial").is_continue());
                assert_eq!(budget.resident(), 6);
                assert_eq!(Tracker::counts(|| drop(pending)).1, [0, 3]);
                assert_eq!(budget.resident(), 0);
                continue;
            };
            Data::try_extend(&mut source, Data::new(suffix.into()).expect("tail")).expect("join");
            let mut copy = Normalize::from(source);
            let parts = Count::new(3);
            for (limit, held) in [(1, 6), (3, 0)] {
                let limit = NonZero::new(limit).expect("limit");
                let step = copy.try_step::<false>(limit, &parts);
                assert!(step.expect("mixed step").is_continue());
                assert_eq!(budget.resident(), held);
            }
            let output = copy
                .try_step::<false>(one.saturating_add(1), &parts)
                .expect("suffix")
                .break_value()
                .expect("complete");
            assert_eq!(output.as_ref(), b"abcdef");
        }
    });
}

#[test]
fn single_part() {
    Capacity(8).scope(|budget| {
        let budget = budget.any();
        let page = resident::Exact::try_slices(budget, [b"_ab_cd"])
            .expect("page")
            .into_shared();
        let mut source = Scatter::ranges(page, &[(1, 3), (4, 6)], 4).expect("ranges");
        let run = resident::Exact::try_slices(budget, [b"ef"])
            .expect("run")
            .into_shared();
        let address = run.as_ref().as_ptr();
        Data::try_extend(&mut source, Data::new(run).expect("empty")).expect("append");
        let page = Part::next(&mut source).expect("page");
        let output = Tracker::fail_after(0, || Normalize::try_finish(&mut source, &Count::ONE))
            .expect("transfer");
        assert!(source.is_none());
        assert_eq!(output.as_ref().as_ptr(), address);
        assert_eq!(output.as_ref(), b"ef");
        assert_eq!(budget.resident(), 8);

        let mut source = Data::new(output);
        Data::try_extend(&mut source, Data::from(page)).expect("prepend");
        drop(Part::next(&mut source).expect("run"));
        assert_eq!(budget.resident(), 6);
        let parts = Count::new(2);
        let failed = Tracker::fail_after(0, || Normalize::try_finish(&mut source, &parts));
        assert!(matches!(
            failed,
            Err(storage::AllocError::Alloc(Allocation(_)))
        ));
        assert_eq!(budget.resident(), 6);
        let output = Normalize::try_finish(&mut source, &parts).expect("retry");
        assert_eq!(output.as_ref(), b"abcd");
        assert!(source.is_none());
        assert_eq!(budget.resident(), 0);
    });
}
