pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{hint, num::NonZero, ptr};

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::{
    alloc,
    base::num::bounded::raw::U32,
    buffer::{
        self,
        bytes::{Source, TryRetain, bounded, bounded::raw::Input, window::reserve},
        hold::{self, ranges},
        resident, segments,
        storage::{self, Shared, alloc::Error},
        write::consume::Consume as _,
    },
};

#[test]
fn copy_prefix() {
    use hold::{limits::Bound, raw::Retain};
    use o3::mem::slot;
    use std::mem::MaybeUninit;

    Capacity(2).scope(|budget| {
        let budget = budget.any();
        let mut body = *b"body";
        let source = bounded::Value::<&[u8]>::try_from(body.as_slice()).expect("bounded body");
        let view = buffer::View::new(&source).try_get(1..3).expect("interior");
        let mut place = MaybeUninit::<Shared<hold::Owner<'_>>>::uninit();
        let address = place.as_ptr();
        let out = Retain::try_share(view, budget, Bound::new(2), slot::Vacant::new(&mut place))
            .expect("share probe")
            .break_value()
            .expect("borrowed prefix cannot share");
        let copy = Retain::try_retain(view, budget, out).expect("two-byte copy");
        assert_eq!(ptr::from_ref(&*copy), address);
        body.fill(0);
        assert_eq!(copy.as_ref(), b"od");
        assert_eq!(budget.resident(), 2);
        drop(copy);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn retains_copy_charge() {
    Capacity(4).scope(|budget| {
        let budget = budget.any();
        let source = bounded::Value::new(*b"body");
        let source = source.view();
        let count: U32<0, { bounded::MAX as u32 }> = (&source).into();
        assert_eq!(count.get(), 4);
        let failed = Tracker::fail_after(0, || hint::black_box(budget.try_copy(&source)));
        assert!(matches!(failed, Err(Error::Allocation(alloc::Exhausted))));
        assert_eq!(budget.resident(), 0);
        assert_eq!(source.as_ref(), b"body");
        {
            let copy = budget.try_copy(&source).expect("retry");
            assert_eq!(copy.as_ref(), b"body");
            assert_eq!(budget.resident(), 4);
        }
        assert_eq!(budget.resident(), 0);
        {
            let charge = budget.try_charge(1).expect("one byte charge");
            let result = budget.try_copy(&source);
            assert!(matches!(result,
                Err(Error::Budget(error))
                if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(3), 3)
            ));
            assert_eq!(charge.capacity(), 1);
        }
        let (mut selected, pointer) = {
            let (copied, activity) = Tracker::counts(|| budget.try_copy(&source));
            let copied = copied.expect("four byte budget");
            assert_eq!(activity, [1, 0]);
            assert_eq!(copied.as_ref(), b"body");
            assert_eq!(budget.resident(), 4);
            let pointer = copied.as_ref().as_ptr();
            let selected =
                Tracker::assert_idle(|| copied.try_clone().expect("retained edge").project(1..3))
                    .expect("interior");
            (selected, pointer)
        };
        assert_eq!(selected.as_ref(), b"od");
        assert_eq!(selected.as_ref().as_ptr(), pointer.wrapping_add(1));
        assert_eq!(budget.resident(), 4);
        selected.try_consume(1).expect("one byte prefix");
        assert_eq!(selected.as_ref(), b"d");
        assert_eq!(budget.resident(), 4);
        selected.try_consume(1).expect("last byte");
        assert!(selected.is_empty());
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn empty_copy() {
    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let source = bounded::Value::new(*b"");
        let source = source.view();
        let copied = Tracker::assert_idle(|| budget.try_copy(&source)).expect("empty copy");
        assert!(copied.is_empty());
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn init_range() {
    use std::mem::MaybeUninit;

    let mut storage = [MaybeUninit::uninit(); 4];
    storage[..3].write_copy_of_slice(b"abc");
    for (start, len) in [(1, U32::exact::<2>()), (3, U32::exact::<0>())] {
        let input = unsafe { Input::initialized(&storage, start, len) };
        let bytes = input.into_prefix().as_slice();
        assert_eq!(bytes.as_ptr(), storage.as_ptr().wrapping_add(start).cast());
        assert_eq!(bytes, &b"abc"[start..]);
    }
}

#[test]
fn prefix_length_bound() {
    use o3::buffer::segments::scatter::Take;

    let prefix = bounded::Value::from(b"bytes");
    let exact: U32<0, 5> = prefix.len();
    let wider: U32<0, 31> = prefix.len();
    assert_eq!(exact.get(), 5);
    assert_eq!(wider.get(), 5);
    let clipped = bounded::Value::<&[u8], 3>::prefix(prefix.as_slice());
    assert_eq!(clipped.len::<3>().get(), 3);
    let mut bytes = prefix.as_slice();
    let chunk = Take::<_, 3>::new(&mut bytes, 5).next().expect("prefix");
    let value = bounded::Value::from(chunk);
    assert!(ptr::eq(value.as_slice(), clipped.as_slice()));
    let empty = bounded::Value::<&[u8], 0>::prefix(prefix.as_slice());
    assert_eq!(empty.len::<0>().get(), 0);
}

#[test]
fn splits_admitted_prefix() {
    // SAFETY: this unchanged literal has exactly the admitted five bytes.
    const PREFIX: bounded::Value<&'static [u8], 5> =
        unsafe { Input::<&[u8], 5>::new(b"bytes") }.into_prefix();
    let (first, rest) = PREFIX.split_first().expect("first byte");
    assert_eq!(*first, b'b');
    assert_eq!(rest.as_slice(), b"ytes");
    assert_eq!(rest.len::<5>().get(), 4);
    assert_eq!(
        rest.as_slice().as_ptr(),
        PREFIX.as_slice().as_ptr().wrapping_add(1)
    );
    let mut tail = rest;
    for expected in *b"ytes" {
        let (byte, next) = tail.split_first().expect("admitted byte");
        assert_eq!(*byte, expected);
        tail = next;
    }
    assert_eq!(tail.len::<5>().get(), 0);
    assert!(tail.split_first().is_none());
}

#[test]
fn admitted_owner() {
    let bytes = Vec::from(&b"bounded"[..]);
    let pointer = bytes.as_ptr();
    let owner = Tracker::assert_idle(|| bounded::Value::try_new(bytes))
        .map_err(|rejected| rejected.into_parts().1)
        .expect("the owned bytes fit the signed count");
    assert_eq!(owner.as_ref(), b"bounded");
    assert_eq!(owner.as_ref().as_ptr(), pointer);
}

#[test]
fn retain_costs_match() {
    let borrowed = b"borrowed".as_slice();
    let source = Source::<Shared>::Borrowed(borrowed);
    assert_eq!(source.as_ref(), borrowed);
    let (result, allocs) = Tracker::count(|| source.try_retain());
    let copied = result.expect("borrowed bytes must retain into owned storage");
    assert_eq!(allocs, 1);
    assert_eq!(copied.as_ref(), borrowed);
    assert_ne!(copied.as_ref().as_ptr(), borrowed.as_ptr());

    let shared = Shared::try_copy(b"shared").expect("shared storage");
    let pointer = shared.as_ref().as_ptr();
    let retained = Tracker::assert_idle(|| shared.try_retain()).expect("direct retention");
    assert_eq!(retained.as_ref().as_ptr(), pointer);

    let shared = Shared::try_copy(b"source").expect("owned source");
    let pointer = shared.as_ref().as_ptr();
    let source = Source::Owned(shared);
    assert_eq!(source.as_ref(), b"source");
    let retained = Tracker::assert_idle(|| source.try_retain()).expect("owned retention");
    assert_eq!(retained.as_ref().as_ptr(), pointer);
    assert_eq!(retained.as_ref(), b"source");
}

#[test]
fn retains_selected_backing() {
    let source = Shared::try_copy(b"_abcdef_").expect("source allocation");
    let start = source.as_ref().as_ptr();
    let plain = source
        .try_get(1..7)
        .expect("plain owner")
        .expect("outer range");
    assert_eq!(Tracker::counts(|| drop(source)).1, [0, 0]);
    assert_eq!(plain.as_ref(), b"abcdef");
    assert_eq!(plain.as_ref().as_ptr(), start.wrapping_add(1));

    let source = storage::Shared::<resident::State<'_>>::from(plain);
    let [scoped, empty] = [1..5, 2..2].map(|range| {
        buffer::View::new(&source)
            .get(range)
            .expect("range")
            .try_own()
            .expect("retain")
            .expect("independent backing")
    });
    assert_eq!(Tracker::counts(|| drop(source)).1, [0, 0]);
    assert_eq!(scoped.as_ref(), b"bcde");
    assert_eq!(scoped.as_ref().as_ptr(), start.wrapping_add(2));
    assert_eq!(Tracker::counts(|| drop(scoped)).1, [0, 1]);
    assert!(empty.is_empty());
    assert_eq!(Tracker::counts(|| drop(empty)).1, [0, 0]);
}

#[test]
fn borrow_frame() {
    let frame = *b"_ab_";
    let sample = Tracker::begin();
    let empty = hold::raw::Set::<_, u16>::try_new(frame.as_slice(), &[], 0).expect("empty plan");
    let empty = empty.try_slice::<Shared>().expect("empty slice");
    assert_eq!(empty.continue_value(), Some(b"".as_slice()));
    let selected = {
        let spans = [(1, 3)];
        let set = hold::raw::Set::<_, u16>::try_new(frame.as_slice(), &spans, 2).expect("one span");
        set.try_slice::<Shared>()
            .expect("singleton slice")
            .continue_value()
            .expect("borrowed frame")
    };
    sample.finish().assert_idle();
    assert_eq!(selected, b"ab");
    assert!(ptr::eq(selected, &frame[1..3]));
}

#[test]
fn validates_compact_ranges() {
    let source = b"_ab__cde_".as_slice();
    let spans = [(1, 3), (5, 8)];
    let ranges = hold::raw::Set::<_, u16>::try_new(source, &spans, 5);
    let set = ranges.expect("complete compact ranges must validate");
    let parts = set.iter().map(|view| view.as_slice());
    assert!(parts.eq([b"ab".as_slice(), b"cde"]));
    assert_eq!(set.contiguous(), None);
    assert_eq!(set.len(), 5);
    assert_eq!(set.count(), segments::Count::new(2));
    let copy = set.try_copy().expect("range copy").expect("nonempty set");
    assert_eq!(copy.as_ref(), b"abcde");
    assert!(matches!(
        hold::raw::Set::<_, u16>::try_new(source, &[(1, 10)], 9)
            .map_err(|rejected| rejected.into_parts().1),
        Err(ranges::Error::Bounds {
            index: 0,
            start: 1,
            end: 10,
            len: 9,
        })
    ));
}

#[test]
fn hot_paths_do_not_alloc() {
    let shared = Shared::try_copy(&[7; 4_096]).expect("hot-path shared backing must allocate once");
    let ((), allocs) = Tracker::count(|| {
        let view = shared
            .try_get(64..4_032)
            .expect("range retention must fit")
            .expect("range must belong to the shared backing");
        hint::black_box(view.as_ref());
        let sibling = shared.try_clone().expect("retained edge must fit");
        let view = sibling
            .project(64..4_032)
            .expect("buffer transition accepted");
        hint::black_box(view.as_ref());
    });
    assert_eq!(allocs, 0);
}

#[test]
fn keeps_spare_capacity() {
    for (limit, consumed, fill) in [(usize::MAX, 0, 3), (8, 3, 99)] {
        let mut ring = Capacity::try_ring::<17>(NonZero::new(8).expect("capacity")).expect("ring");
        reserve::Append::try_new(&mut ring, [b"abcdefgh"], limit)
            .expect("usable capacity")
            .commit();
        if consumed == 0 {
            Capacity(0).rejects(reserve::Append::try_new(&mut ring, [b"x"], limit), 1);
        } else {
            {
                let mut read = reserve::Prefix::new(&mut ring, usize::MAX);
                assert_eq!(read.len(), 8);
                read.truncate(consumed);
                read.truncate(7);
                assert_eq!(read.len(), consumed);
                assert_eq!(read.as_slices(), (&b"abc"[..], &[][..]));
            }
            assert_eq!(ring.len(), 8);
            reserve::Prefix::new(&mut ring, consumed).commit();
        }
        let rest = &b"abcdefgh"[consumed..];
        assert_eq!(ring.as_slices(), (rest, &[][..]));
        ring.finish(&[42; 17]);
        assert_eq!(ring.len(), 25 - consumed);
        if consumed == 0 {
            ring.finish(&[99; 17]);
        }
        assert_eq!(
            ring.as_slices().0.split_at(rest.len()),
            (rest, &[42; 17][..])
        );
        let read = reserve::Prefix::new(&mut ring, usize::MAX);
        assert_eq!(read.len(), 25 - consumed);
        let ring = read.commit();
        assert_eq!(ring.len(), 0);
        reserve::Append::try_new(ring, [&[fill; 25]], usize::MAX)
            .expect("closed capacity")
            .commit();
        assert_eq!(ring.len(), 25);
        if consumed == 0 {
            ring.finish(&[99; 17]);
        }
        assert_eq!(ring.as_slices(), (&[fill; 25][..], &[][..]));
    }
}

#[test]
fn borrows_exact_tail() {
    let mut ring = Capacity::try_ring::<2>(NonZero::new(4).expect("capacity")).expect("ring");
    reserve::Append::try_new(&mut ring, [b"abcd".as_slice()], 4)
        .expect("initial bytes fit")
        .commit();
    reserve::Prefix::new(&mut ring, 3).commit();
    reserve::Append::try_new(&mut ring, [b"e".as_slice()], 4)
        .expect("one more byte fits")
        .commit();
    use o3::buffer::write::{Commit, Sink as _};

    assert!(ring.try_tail(2, 0).is_none());
    assert!(ring.try_tail(1, 2).is_none());
    let mut tail = ring.try_tail(1, 1).expect("last contiguous byte");
    let mut bytes = tail.spare(0);
    bytes.write_slice(b"f").expect("one byte");
    Commit::commit(bytes);
    tail.defer();
    assert_eq!(ring.as_slices().0, b"de");
    reserve::Append::try_new(&mut ring, [], 4)
        .expect("empty batch")
        .commit();
    ring.publish();
    ring.publish();
    assert_eq!(ring.as_slices(), (b"def".as_slice(), [].as_slice()));

    reserve::Prefix::new(&mut ring, 3).commit();
    let mut tail = ring.try_tail(4, 0).expect("empty");
    let mut bytes = tail.spare(3);
    assert_eq!(bytes.remaining(), 1);
    bytes.write_slice(b"h").expect("headers");
    Commit::commit(bytes);
    let mut data = tail.try_prefixed::<1>(2).expect("two body bytes");
    data.body().write_slice(b"ab").expect("body");
    assert_eq!(data.as_ref(), b"ab");
    data.finish(*b"+", 1).expect("select prefix");
    tail.defer();
    ring.publish();
    assert_eq!(ring.as_slices().0, b"h+a");

    let mut tail = ring.try_tail(1, 0).expect("postfix");
    let mut data = tail.try_prefixed::<1>(0).expect("empty body");
    assert_eq!(data.body().remaining(), 0);
    data.finish(*b"!", 0).expect("empty");
    tail.defer();
    reserve::Prefix::new(&mut ring, 3).commit();
    ring.publish();
    assert!(ring.is_empty());

    let mut tail = ring.try_tail(4, 0).expect("empty");
    let data = tail.try_prefixed::<1>(3).expect("prefixed");
    assert!(data.finish(*b"!", 1).is_err());
    let mut bytes = tail.spare(0);
    bytes.write_slice(b"xy").expect("fresh suffix");
    Commit::commit(bytes);
    tail.defer();
    reserve::Append::try_new(&mut ring, [b"z"], 4)
        .expect("replace")
        .commit();
    ring.publish();
    assert_eq!(ring.as_slices().0, b"z");
}

#[test]
fn wraps_reserved_bytes() {
    let mut ring = Capacity::try_ring::<17>(NonZero::new(8).expect("capacity")).expect("ring");
    reserve::Append::try_new(&mut ring, [b"abcdefgh"], 8)
        .expect("prefix")
        .commit();
    let read = reserve::Prefix::new(&mut ring, 7);
    assert_eq!(read.len(), 7);
    read.commit();
    reserve::Append::try_new(&mut ring, [b"ijkl", b"mno"], 8)
        .expect("body")
        .commit();
    ring.finish(&[42; 17]);
    let (first, second) = ring.as_slices();
    assert_eq!(first, [b"hijklmno".as_slice(), &[42; 10]].concat());
    assert_eq!(second, &[42; 7]);
    let read = reserve::Prefix::new(&mut ring, 9);
    assert_eq!(read.len(), 9);
    read.commit();
    assert_eq!(ring.len(), 16);
    let (first, second) = ring.as_slices();
    assert_eq!([first, second].concat(), &[42; 16]);
}

#[test]
fn admission_is_atomic() {
    let mut ring = Capacity::try_ring::<17>(NonZero::new(8).expect("capacity")).expect("ring");
    let batch = reserve::Append::try_new(&mut ring, [b"abcde", b"fghi"], 8);
    Capacity(3).rejects(batch, 4);
    assert_eq!(ring.len(), 0);
    assert!(reserve::Append::try_new(&mut ring, [b"abcdefgh"], 8).is_ok());
    assert_eq!(ring.len(), 0);
    ring.finish(&[42; 17]);
    assert_eq!(ring.as_slices().0, &[42; 17]);
}

#[test]
fn rejects_overflow() {
    let max = isize::MAX as usize;
    for size in [usize::MAX, max] {
        let capacity = NonZero::new(size).expect("capacity");
        let result = reserve::Plan::<17>::new(capacity);
        assert!(matches!(result, Err(error) if error == reserve::Error { capacity, reserved: 17 }));
    }
    let logical = NonZero::new(max - 17).expect("capacity");
    let plan = reserve::Plan::<17>::new(logical).expect("exact allocation ceiling");
    assert_eq!(plan.capacity().get(), max);
}
