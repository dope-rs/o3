pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{hint, num::NonZero};

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::{
    alloc,
    base::num::bounded::raw::U32,
    buffer::{
        self,
        bytes::{Prefix, Source, TryRetain, bounded, bounded::raw::Input, window::reserve},
        hold::{self, ranges},
        resident, segments,
        storage::{self, Shared, alloc::Error},
        write::consume::Consume as _,
    },
};

#[test]
fn retains_copy_charge() {
    Capacity(4).scope(|budget| {
        let budget = budget.any();
        let source = bounded::Value::new(*b"body");
        let source = source.view();
        let count: U32<0, { bounded::MAX as u32 }> = (&source).into();
        assert_eq!(count.get(), 4);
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
            let (selected, hot) =
                Tracker::activity(|| copied.try_clone().expect("retained edge").project(1..3));
            let selected = selected.expect("buffer transition accepted");

            hot.assert_idle();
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
fn copy_failure() {
    Capacity(4).scope(|budget| {
        let budget = budget.any();
        let source = bounded::Value::new(*b"body");
        let source = source.view();
        let result = Tracker::fail_after(0, || hint::black_box(budget.try_copy(&source)));
        assert!(matches!(result, Err(Error::Allocation(alloc::Exhausted))));
        assert_eq!(budget.resident(), 0);
        assert_eq!(source.as_ref(), b"body");
        {
            let copied = budget
                .try_copy(&source)
                .expect("retry uses restored credit");
            assert_eq!(copied.as_ref(), b"body");
            assert_eq!(budget.resident(), 4);
        }
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn empty_copy() {
    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let source = bounded::Value::new(*b"");
        let source = source.view();
        let (copied, activity) = Tracker::activity(|| budget.try_copy(&source));
        let copied = copied.expect("empty copy needs no credit");
        assert!(copied.is_empty());
        activity.assert_idle();
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn prefix_length_bound() {
    let prefix = Prefix::from(b"bytes");
    let exact: U32<0, 5> = prefix.len();
    let wider: U32<0, 31> = prefix.len();
    assert_eq!(exact.get(), 5);
    assert_eq!(wider.get(), 5);
    let clipped = Prefix::<3>::new(prefix.as_slice());
    assert_eq!(clipped.len::<3>().get(), 3);
    let empty = Prefix::<0>::new(prefix.as_slice());
    assert_eq!(empty.len::<0>().get(), 0);
}

#[test]
fn splits_admitted_prefix() {
    // SAFETY: this unchanged literal has exactly the admitted five bytes.
    const PREFIX: Prefix<'static, 5> = unsafe { Input::<&[u8], 5>::new(b"bytes") }.into_prefix();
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
    let (owner, activity) = Tracker::activity(|| bounded::Value::try_new(bytes));
    let owner = owner
        .map_err(|rejected| rejected.into_parts().1)
        .expect("the owned bytes fit the signed count");
    activity.assert_idle();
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

    let shared =
        (storage::Shared::try_copy(b"shared")).expect("shared storage backing must allocate");
    let pointer = shared.as_ref().as_ptr();
    let (result, allocs) = Tracker::count(|| TryRetain::try_retain(shared));
    let retained = result.expect("shared storage must retain without allocation");
    assert_eq!(allocs, 0);
    assert_eq!(retained.as_ref().as_ptr(), pointer);

    let shared =
        (storage::Shared::try_copy(b"source")).expect("owned source backing must allocate");
    let pointer = shared.as_ref().as_ptr();
    let source = Source::Owned(shared);
    assert_eq!(source.as_ref(), b"source");
    let (result, allocs) = Tracker::count(|| source.try_retain());
    let retained = result.expect("owned source must retain without allocation");
    assert_eq!(allocs, 0);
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
    let scoped = buffer::View::new(&source)
        .get(1..5)
        .expect("inner range")
        .try_own()
        .expect("retained owner")
        .expect("independent backing");
    let empty = buffer::View::new(&source)
        .get(2..2)
        .expect("empty range")
        .try_own()
        .expect("empty owner")
        .expect("independent empty");
    assert_eq!(Tracker::counts(|| drop(source)).1, [0, 0]);
    assert_eq!(scoped.as_ref(), b"bcde");
    assert_eq!(scoped.as_ref().as_ptr(), start.wrapping_add(2));
    assert_eq!(Tracker::counts(|| drop(scoped)).1, [0, 1]);
    assert!(empty.is_empty());
    assert_eq!(Tracker::counts(|| drop(empty)).1, [0, 0]);
}

#[test]
fn validates_compact_ranges() {
    let source = b"_ab__cde_".as_slice();
    let spans = [(1, 3), (5, 8)];
    let ranges = hold::raw::Set::<_, u16>::try_new(source, &spans, 5);
    let set = ranges.expect("complete compact ranges must validate");
    let parts = set.iter().map(|view| view.as_slice()).collect::<Vec<_>>();

    assert_eq!(parts, [b"ab".as_slice(), b"cde".as_slice()]);
    assert_eq!(set.contiguous(), None);
    assert_eq!(set.len(), 5);
    assert!(set.count() == segments::Count::TWO);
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
    let plan = (reserve::Plan::<17>::new(NonZero::<usize>::MIN.saturating_add(7)))
        .expect("the terminal and eight usable bytes must be representable");
    let mut ring = (reserve::raw::Ring::try_new(plan)).expect("the reserved ring must allocate");
    reserve::Append::try_new(&mut ring, [&b"abcdefgh"[..]], usize::MAX)
        .map(reserve::Append::commit)
        .as_ref()
        .expect("required fixture outcome");
    let error = reserve::Append::try_new(&mut ring, [&b"x"[..]], usize::MAX)
        .err()
        .expect("ordinary writes cannot consume the terminal reservation");
    assert_eq!(error.into_parts(), (NonZero::<usize>::MIN, 0));
    assert_eq!(ring.as_slices(), (&b"abcdefgh"[..], &[][..]));
    ring.finish(&[42; 17]);
    assert_eq!(ring.len(), 25);
    assert_eq!(
        ring.as_slices().0,
        [b"abcdefgh".as_slice(), &[42; 17]].concat()
    );
    ring.finish(&[99; 17]);
    assert_eq!(ring.len(), 25);
    let read = reserve::Prefix::new(&mut ring, usize::MAX);
    assert_eq!(read.len(), 25);
    read.commit();
    {
        (reserve::Append::try_new(&mut ring, [&[3; 25][..]], usize::MAX)
            .map(reserve::Append::commit))
        .as_ref()
        .expect("required fixture outcome");
    };
    assert_eq!(ring.len(), 25);
    ring.finish(&[99; 17]);
    assert_eq!(ring.as_slices().0, &[3; 25]);
}

#[test]
fn borrows_exact_tail() {
    let plan = reserve::Plan::<2>::new(NonZero::new(4).expect("capacity")).expect("ring plan");
    let mut ring = reserve::raw::Ring::try_new(plan).expect("ring allocation");
    reserve::Append::try_new(&mut ring, [b"abcd".as_slice()], 4)
        .expect("initial bytes fit")
        .commit();
    reserve::Prefix::new(&mut ring, 3).commit();
    reserve::Append::try_new(&mut ring, [b"e".as_slice()], 4)
        .expect("one more byte fits")
        .commit();
    // SAFETY: two ordinary bytes are vacant, with only one before wrap.
    assert!(unsafe { ring.tail(2) }.is_none());
    // SAFETY: one byte fits and is initialized before it is published.
    unsafe {
        ring.tail(1).expect("last contiguous byte")[0].write(b'f');
        ring.publish([], 1);
    }
    assert_eq!(ring.as_slices(), (b"def".as_slice(), [].as_slice()));
}

#[test]
fn wraps_reserved_bytes() {
    let plan = (reserve::Plan::<17>::new(NonZero::<usize>::MIN.saturating_add(7)))
        .expect("the terminal and eight usable bytes must be representable");
    let mut ring = (reserve::raw::Ring::try_new(plan)).expect("the reserved ring must allocate");
    reserve::Append::try_new(&mut ring, [&b"abcdefgh"[..]], 8)
        .map(reserve::Append::commit)
        .as_ref()
        .expect("required fixture outcome");
    let read = reserve::Prefix::new(&mut ring, 7);
    assert_eq!(read.len(), 7);
    read.commit();
    reserve::Append::try_new(&mut ring, [&b"ijkl"[..], &b"mno"[..]], 8)
        .map(reserve::Append::commit)
        .as_ref()
        .expect("required fixture outcome");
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
    let plan = (reserve::Plan::<17>::new(NonZero::<usize>::MIN.saturating_add(7)))
        .expect("the terminal and eight usable bytes must be representable");
    let mut ring = (reserve::raw::Ring::try_new(plan)).expect("the reserved ring must allocate");
    let error = reserve::Append::try_new(&mut ring, [&b"abcde"[..], &b"fghi"[..]], 8)
        .err()
        .expect("every source must fit before the first write");
    assert_eq!(
        error.into_parts(),
        (NonZero::<usize>::MIN.saturating_add(3), 3)
    );
    assert_eq!(ring.len(), 0);
    reserve::Append::try_new(&mut ring, [&b"abcdefgh"[..]], 8)
        .as_ref()
        .expect("required fixture outcome");
    assert_eq!(ring.len(), 0);
    ring.finish(&[42; 17]);
    assert_eq!(ring.as_slices().0, &[42; 17]);
}

#[test]
fn rejects_overflow() {
    let logical = NonZero::<usize>::MAX;
    let result = reserve::Plan::<17>::new(logical);
    assert!(matches!(result, Err(error) if error == reserve::Error {
        capacity: logical,
        reserved: 17,
    }));
    let logical = NonZero::<usize>::MIN.saturating_add(isize::MAX as usize - 1);
    assert!(reserve::Plan::<17>::new(logical).is_err());
    let logical = NonZero::<usize>::MIN.saturating_add(isize::MAX as usize - 18);
    let plan = (reserve::Plan::<17>::new(logical))
        .expect("the exact allocation ceiling must be representable");
    assert_eq!(plan.capacity().get(), isize::MAX as usize);
}

#[test]
fn owns_selected_prefix() {
    let plan = (reserve::Plan::<17>::new(NonZero::<usize>::MIN.saturating_add(7)))
        .expect("the ring plan must fit");
    let mut ring = (reserve::raw::Ring::try_new(plan)).expect("the ring must allocate");
    reserve::Append::try_new(&mut ring, [&b"abcdefgh"[..]], 8)
        .map(reserve::Append::commit)
        .as_ref()
        .expect("required fixture outcome");
    {
        let mut read = reserve::Prefix::new(&mut ring, usize::MAX);
        assert_eq!(read.total(), 8);
        read.truncate(3);
        read.truncate(7);
        assert_eq!(read.len(), 3);
        assert_eq!(read.as_slices(), (&b"abc"[..], &[][..]));
    }
    assert_eq!(ring.len(), 8);
    let read = reserve::Prefix::new(&mut ring, 3);
    let ring = read.commit();
    assert_eq!(ring.as_slices(), (&b"defgh"[..], &[][..]));
    ring.finish(&[42; 17]);
    let read = reserve::Prefix::new(ring, usize::MAX);
    assert_eq!(read.len(), 22);
    let ring = read.commit();
    assert_eq!(ring.len(), 0);
    {
        (reserve::Append::try_new(ring, [&[99; 25][..]], usize::MAX).map(reserve::Append::commit))
            .as_ref()
            .expect("required fixture outcome");
    };
    assert_eq!(ring.as_slices(), (&[99; 25][..], &[][..]));
}
