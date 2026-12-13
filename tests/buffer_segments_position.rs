pub mod common;

use std::{num::NonZero, ops::ControlFlow};

use common::buffer::scatter::Scatter;
use o3::{
    base::Either,
    buffer::{
        hold::Charge,
        raw::Scatter as _,
        segments::scatter::lanes::{Lanes, Member},
        storage,
    },
    depot::{self, array, queue::pool},
};

#[test]
fn retains_anchor() {
    let header = Scatter::metadata(4, 1).expect("pool");
    let chunks = Scatter::copied([b"ab", b"cd", b"ef", b"gh"]).expect("owners");
    let mut runs = Scatter::lane(&header, chunks.into_iter().map(Into::into)).expect("lane");
    let data = runs.try_take(0..8).expect("partition").expect("nonempty");
    let mut lanes = Lanes::try_new(pool::Plan::new(4, 1).expect("plan")).expect("lanes");
    let mut lane = lanes.try_bind_mut(0).expect("lane");
    let members = array::Vec::from([
        Member::Owned(Vec::new()),
        Member::Retained(data),
        Member::Copied(Vec::new()),
        Member::Owned(b"ij".to_vec()),
    ]);
    lane.try_extend(&mut members.into_iter()).expect("full");
    let mut extra = array::Vec::from([Member::Owned(b"kl".to_vec())]).into_iter();
    let error = lane.try_extend(&mut extra).err().expect("no room");
    assert_eq!(
        (error.requested.get(), error.available, extra.len()),
        (1, 0, 1)
    );

    let whole = b"abcdefghij";
    for offset in (0..whole.len() as u64).chain([u64::MAX, 10, 11, 3, 8]) {
        for resume in [true, false] {
            let spans = if resume {
                lane.seek(offset)
            } else {
                lane.replay(offset)
            };
            if offset >= whole.len() as u64 {
                assert!(spans.is_none());
                continue;
            }
            let mut rest = &whole[offset as usize..];
            for mut span in spans.expect("hit") {
                let chunks = span.take_bytes(usize::MAX);
                assert!(!chunks.is_empty());
                let (prefix, tail) = rest.split_at(chunks.len());
                assert!(chunks.flat_map(|part| part.bytes()).eq(prefix));
                rest = tail;
            }
            assert!(rest.is_empty());
        }
    }

    let one = NonZero::<usize>::MIN;
    let two = one.saturating_add(1);
    assert!(matches!(
        lane.retire::<0>(0, one),
        Some(Ok(ControlFlow::Break((_, 1))))
    ));
    lane.try_extend(&mut extra).expect("recycled head");
    assert_eq!(
        lane.retire::<0>(9, one).expect("head").err(),
        Some(depot::Bounds {
            index: 9,
            capacity: 8
        })
    );
    let Some(Ok(ControlFlow::Continue(trim))) = lane.retire::<0>(0, one) else {
        unreachable!("logical")
    };
    assert_eq!((trim.front, trim.resident, trim.segments), (1, 0, 0));
    let mut tail = lane.seek(8).expect("later member");
    let first = tail.next().expect("old tail");
    assert!(matches!(tail.next(), Some(Either::Right(b"kl"))));
    assert!(matches!(first, Either::Right(b"ij")));

    for (start, front, ack, suffix) in [(3, 1, one, b"cdefgh".as_slice()), (0, 0, two, b"efgh")] {
        assert!(lane.seek(start).is_some());
        let Some(Ok(ControlFlow::Continue(trim))) = lane.retire::<1>(front, ack) else {
            unreachable!("physical")
        };
        assert_eq!((trim.front, trim.resident, trim.segments), (0, 2, 1));
        assert_eq!(trim.proof, [Charge::from_commit(2, 2, 1)]);
        let Some(Either::Left(cursor)) = lane.seek(0).expect("rebased").next() else {
            unreachable!("retained")
        };
        assert!(cursor.flatten().eq(suffix));
    }
    let Some(Ok(ControlFlow::Continue(trim))) = lane.retire::<0>(0, one.saturating_add(2)) else {
        unreachable!("collapse")
    };
    assert_eq!((trim.front, trim.resident, trim.segments), (1, 2, 1));
    assert!(header.available() == header.capacity());
    let Some(Either::Left(cursor)) = lane.seek(1).expect("collapsed").next() else {
        unreachable!("last")
    };
    assert!(cursor.flatten().eq(b"h"));
    assert!(matches!(
        lane.retire::<1>(1, two),
        Some(Ok(ControlFlow::Break((_, 1))))
    ));
    assert!(lane.seek(3).is_some());
    while lane.pop_front().is_some() {}
    assert!(lane.seek(0).is_none());
    lane.try_extend(&mut array::Vec::from([Member::Copied(b"xy".to_vec())]).into_iter())
        .expect("reuse");
    assert!(matches!(
        lane.seek(1).expect("new owner").next(),
        Some(Either::Right(b"y"))
    ));
}

#[test]
fn reserves_members() {
    use o3::depot::capacity::Count;
    let mut lanes = Lanes::try_new(pool::Plan::new(3, 1).expect("plan")).expect("lanes");
    let lane = lanes.try_bind_mut(0).expect("lane");
    let err = lane.try_reserve(Count::new(4)).err().expect("short");
    assert_eq!((err.requested.get(), err.available), (4, 3));
    let mut lane = lanes.try_bind_mut(0).expect("lane");
    for (count, rows, offset, suffix) in [(3, &[b"ab"][..], 1, b"b"), (2, &[b"cd", b"ef"], 3, b"d")]
    {
        let partial = rows.len() < count as usize;
        let mut grant = lane.try_reserve(Count::new(count)).expect("reserve");
        for row in rows {
            grant
                .vacant()
                .expect("slot")
                .append(Member::Owned(row.to_vec()));
        }
        assert_eq!(grant.vacant().is_some(), partial);
        drop(grant);
        lane = lanes.try_bind_mut(0).expect("lane");
        if !partial {
            assert!(lane.vacant().is_none());
        }
        assert!(matches!(
            lane.seek(offset).expect("suffix").next(),
            Some(Either::Right(bytes)) if bytes == suffix
        ));
    }
}

#[test]
fn releases_members() {
    use o3::buffer::{storage::inline, write::Sink};
    let header = Scatter::metadata(2, 1).expect("pool");
    let mut lanes = Lanes::try_new(pool::Plan::new(1, 1).expect("plan")).expect("lanes");
    let mut lane = lanes.try_bind_mut(0).expect("lane");
    for enabled in [false, true] {
        let chunks = Scatter::copied([b"ab", b"cd"]).expect("owners");
        let mut runs = Scatter::lane(&header, chunks.into_iter().map(Into::into)).expect("lane");
        let data = runs.try_take(0..4).expect("take").expect("data");
        lane.vacant().expect("slot").append(Member::Retained(data));
        let head = lane.pop_front().expect("retained");
        let counts = if enabled {
            let item = Member::release::<1>(head);
            assert_eq!(item.proof, [Charge::from_commit(4, 4, 2)]);
            (item.resident, item.segments)
        } else {
            let item = Member::release::<0>(head);
            (item.resident, item.segments)
        };
        assert_eq!(counts, (4, 2));
        assert!(header.available() == header.capacity());
    }
    let bytes = b"cache".to_vec();
    let ptr = bytes.as_ptr();
    let cap = bytes.capacity();
    lane.vacant().expect("slot").append(Member::Copied(bytes));
    let item = Member::release::<1>(lane.pop_front().expect("cached"));
    assert_eq!(item.copied.as_ref().expect("recycle").as_ptr(), ptr);
    assert_eq!(item.proof, [Charge::from_commit(5, cap, 1)]);
    let mut owned = storage::Owned::try_with(5).expect("capacity");
    owned.write_slice(b"ab").expect("write");
    let inline = inline::Bytes::from_slice(b"a").expect("inline");
    let exact = storage::Exact::try_copy(b"abc").expect("exact");
    for (member, logical, resident) in [
        (Member::Inline(inline), 0, 0),
        (Member::Allocated(owned), 2, 5),
        (Member::Complete(exact), 3, 3),
        (Member::Owned(b"abcd".to_vec()), 4, 4),
    ] {
        lane.vacant().expect("slot").append(member);
        let item = Member::release::<1>(lane.pop_front().expect("member"));
        assert_eq!((item.segments, item.resident), (1, resident));
        assert_eq!(item.proof, [Charge::from_owner(logical, resident)]);
        assert!(item.copied.is_none());
    }
}

#[test]
fn writes_spans() {
    use o3::buffer::write::{Sink, raw::Slice};
    let mut lanes = Lanes::try_new(pool::Plan::new(2, 1).expect("plan")).expect("lanes");
    let mut lane = lanes.try_bind_mut(0).expect("lane");
    for row in [b"abc", b"def"] {
        lane.vacant()
            .expect("slot")
            .append(Member::Owned(row.to_vec()));
    }
    let mut bytes = [0; 8];
    let mut out = Slice::new(&mut bytes);
    out.write_byte(b'!').expect("prefix");
    for (count, room) in [(7, 6), (6, 5)] {
        let need = NonZero::new(count).expect("count");
        let err = lane
            .seek(1)
            .expect("seek")
            .try_write(&mut out, [b"h"], need)
            .err()
            .expect("short");
        assert_eq!(err.into_parts(), (need, room));
        assert_eq!(out.as_ref(), b"!");
    }
    lane.replay(1)
        .expect("replay")
        .try_write(&mut out, [b"a", b"bc"], NonZero::new(4).expect("count"))
        .expect("exact");
    assert_eq!(out.as_ref(), b"!abcbcde");
}
