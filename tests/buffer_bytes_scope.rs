pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{num::NonZero, ops};

use common::{
    alloc::system::Tracker,
    buffer::{Trailer, domain::Capacity},
};
use o3::{
    alloc,
    base::{cell::region, num::bounded::U64},
    buffer::{
        self,
        bytes::{
            scope,
            scope::Source as _,
            window::reserve::{Append, Plan, Prefix, Ring},
        },
        pool, resident, storage, write,
    },
};

#[test]
fn transfers_frozen() {
    let pool = pool::Pool::try_new(1, 32).expect("head pool");
    for (bounds, expected) in [(2..5, b"cde".as_slice()), (2..2, b"")] {
        let copied = pool.try_copy_mut(b"abcdefgh").expect("head fits");
        let frozen = copied.expect("pool slot").freeze();
        let shared = Tracker::assert_idle(|| frozen.into_shared());
        region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(shared, seed);
            let selected = &owner.as_ref()[bounds];
            let pointer = selected.as_ptr();
            let range = owner.view().select(selected).expect("head subslice");
            let (body, allocs) = Tracker::count(|| owner.project(range));
            assert_eq!(allocs, 0);
            assert_eq!(body.as_ref(), expected);
            if !expected.is_empty() {
                assert_eq!(body.as_ref().as_ptr(), pointer);
            }
            assert_eq!(pool.acquire().is_some(), expected.is_empty());
        });
        assert!(pool.acquire().is_some());
    }
}

#[test]
fn rejects_foreign_storage() {
    let first = storage::Shared::try_copy(b"same bytes").expect("the first owner must allocate");
    let second = storage::Shared::try_copy(b"same bytes").expect("the second owner must allocate");
    assert!(buffer::View::new(&first).select(second.as_ref()).is_none());
    region::Seed::scope(&mut (), |seed, ()| {
        let first = scope::Owner::new(first, seed);
        assert!(first.view().select(second.as_ref()).is_none());
        assert!(first.view().select(first.as_ref()).is_some());
    });
}

#[test]
fn selects_nested_bounds() {
    let source = &b"abcdef"[..];
    let view = buffer::View::new(&source);
    let nested = view.select(&source[1..5]).expect("contained selection");
    assert_eq!(nested.as_slice(), b"bcde");
    assert!(nested.select(&source[..1]).is_none());
    assert!(nested.select(&source[4..]).is_none());
    let empty = nested.select(&source[5..5]).expect("empty endpoint");
    assert_eq!(empty.as_slice().as_ptr(), source[5..].as_ptr());
    assert!(empty.is_empty());
}

#[test]
fn retains_vec_backing() {
    let mut bytes = Vec::from(&b"abcdef"[..]);
    let pointer = bytes.as_ptr();
    let capacity = bytes.capacity();
    for (bounds, expected) in [(1..5, &b"bcde"[..]), (3..3, b"")] {
        bytes = Tracker::assert_idle(|| {
            region::Seed::scope(&mut (), |seed, ()| {
                let owner = scope::Owner::new(bytes, seed);
                let range = owner.view().try_get(bounds).expect("interior range");
                owner.project(range)
            })
        });
        assert_eq!(bytes, expected);
        assert_eq!(bytes.as_ptr(), pointer);
        assert_eq!(bytes.capacity(), capacity);
    }
}

#[test]
fn returns_rejected_owners() -> Result<(), storage::AllocError> {
    for bounds in [
        ops::Range { start: 5, end: 4 },
        0..7,
        7..7,
        usize::MAX..usize::MAX,
    ] {
        let shared = storage::Shared::try_copy(b"abcdef")?;
        let pointer = shared.as_ref().as_ptr();
        let (shared, error) = Tracker::assert_idle(|| shared.project(bounds.clone()))
            .err()
            .expect("invalid bounds")
            .into_parts();
        assert_eq!(
            (error.start(), error.end(), error.len()),
            (bounds.start, bounds.end, 6)
        );
        assert_eq!(shared.as_ref(), b"abcdef");
        assert_eq!(shared.as_ref().as_ptr(), pointer);
    }
    Ok(())
}

#[test]
fn honors_policy_capacity() {
    let mut ring = Capacity::try_ring::<1>(NonZero::new(8).expect("capacity")).expect("ring");
    Append::try_new(&mut ring, [b"ab"], 8)
        .expect("prefix")
        .commit();
    Capacity(2).rejects(Append::try_new(&mut ring, [b"cde"], 4), 3);
    assert_eq!(ring.as_slices(), (&b"ab"[..], &[][..]));
    Append::try_new(&mut ring, [b"cd"], 4)
        .expect("policy limit")
        .commit();
    Append::try_new(&mut ring, [b"efgh"], 8)
        .expect("physical limit")
        .commit();
    assert_eq!(ring.as_slices(), (&b"abcdefgh"[..], &[][..]));
    Capacity(0).rejects(Append::try_new(&mut ring, [b"i"], usize::MAX), 1);
    assert_eq!(ring.as_slices(), (&b"abcdefgh"[..], &[][..]));
}

#[test]
fn retains_wrapped_sources() {
    let mut ring = Capacity::try_ring::<1>(NonZero::new(7).expect("capacity")).expect("ring");
    Append::try_new(&mut ring, [b"abcdef"], 8)
        .expect("prefix")
        .commit();
    let read = Prefix::new(&mut ring, 5);
    assert_eq!(read.len(), 5);
    read.commit();

    let sources = [b"gh".as_slice(), b"ijkl"];
    assert!(Append::try_new(&mut ring, sources, 8).is_ok());
    assert_eq!(ring.as_slices(), (&b"f"[..], &[][..]));

    Capacity(4).rejects(Append::try_new(&mut ring, [b"gh", b"ijklm"], 8), 5);
    assert_eq!(ring.as_slices(), (&b"f"[..], &[][..]));

    Append::try_new(&mut ring, sources, 8)
        .expect("after cancellation")
        .commit();
    assert_eq!(ring.as_slices(), (&b"fgh"[..], &b"ijkl"[..]));
}

#[test]
fn keeps_mutable_owner() {
    let mut bytes = *b"abcdef";
    let pointer = bytes.as_ptr();
    let two = NonZero::<usize>::MIN.saturating_add(1);
    let suffix = region::Seed::scope(&mut (), |seed, ()| {
        let owner = scope::Owner::new(bytes.as_mut_slice(), seed);
        let (prefix, suffix, range) = owner.view().try_split_at(two).expect("prefix fits");
        assert_eq!(prefix, b"ab");
        assert_eq!(prefix.as_ptr(), pointer);
        assert_eq!(suffix.as_ptr(), pointer.wrapping_add(2));
        owner.project(range)
    });
    assert_eq!(suffix, b"cdef");
    assert_eq!(suffix.as_ptr(), pointer.wrapping_add(2));

    let five = NonZero::<usize>::MIN.saturating_add(4);
    let mut suffix = region::Seed::scope(&mut (), |seed, ()| {
        let owner = scope::Owner::new(suffix, seed);
        Capacity(4).rejects(owner.view().try_split_at(five), 5);
        owner.into_inner()
    });
    assert_eq!(suffix, b"cdef");
    assert_eq!(suffix.as_ptr(), pointer.wrapping_add(2));

    buffer::raw::Input::from(&mut suffix)
        .try_prefix::<2>(1, two)
        .expect("two bytes")
        .commit();
    assert_eq!(suffix, b"ef");
    assert_eq!(suffix.as_ptr(), pointer.wrapping_add(4));
    suffix[0] = b'E';
    assert_eq!(&bytes, b"abcdEf");
}

fn trailer<S: buffer::raw::Source + buffer::raw::Store>(source: S) -> S {
    let pointer = source.as_ref().as_ptr();
    let (header, payload) = region::Seed::scope(&mut (), |seed, ()| {
        let owner = scope::Owner::new(source, seed);
        let Trailer::<4>(tail, range) = owner.view().try_into().expect("trailer fits");
        assert_eq!(tail.as_ptr(), pointer.wrapping_add(2));
        let header = u32::from_le_bytes(*tail);
        (header, owner.project(range))
    });
    assert_eq!(header, 0x0605_0403);
    assert_eq!(payload.as_ref(), &[1, 2]);
    assert_eq!(payload.as_ref().as_ptr(), pointer);
    payload
}

#[test]
fn trailer_keeps_owner() {
    let source = [1, 2, 3, 4, 5, 6];
    let borrowed = storage::Shared::<resident::State<'_>>::from(source.as_slice());
    assert_eq!(trailer(borrowed).as_ref().as_ptr(), source.as_ptr());
    trailer(storage::Shared::try_copy(&source).expect("shared owner"));

    let bytes = source.to_vec();
    let capacity = bytes.capacity();
    assert_eq!(trailer(bytes).capacity(), capacity);
}

#[test]
fn clones_scoped_ranges() {
    let source = storage::Shared::try_copy(b"abcdef").expect("source allocation");
    let pointer = source.as_ref().as_ptr();
    let source = storage::Shared::<resident::State<'_>>::from(source);
    let (left, right) = Tracker::assert_idle(|| {
        region::Seed::scope(&mut (), |seed, ()| {
            let owner = scope::Owner::new(source, seed);
            let cloned = owner.try_clone().expect("same source retention");
            let view = owner.view();
            let bytes = &view.as_slice()[1..3];
            let first = view.select(bytes).expect("first selection");
            let second = view.try_get(3..6).expect("second selection");
            assert_eq!(bytes, b"bc");
            (cloned.project(first), owner.project(second))
        })
    });
    let bytes = region::Seed::scope(&mut (), |seed, ()| {
        scope::Owner::new(&left, seed).borrow().as_slice()
    });
    assert_eq!(bytes, b"bc");
    assert_eq!(bytes.as_ptr(), pointer.wrapping_add(1));
    assert_eq!(right.as_ref(), b"def");
    assert_eq!(right.as_ref().as_ptr(), pointer.wrapping_add(3));
}

#[test]
fn finishes_in_place() {
    let mut ring = Capacity::try_ring::<17>(NonZero::new(32).expect("capacity")).expect("ring");
    Tracker::assert_idle(|| {
        Append::try_new(&mut ring, [b"head", b"body"], 32)
            .expect("payload")
            .commit();
        assert_eq!(ring.as_slices(), (&b"headbody"[..], &[][..]));
        ring.finish(&[42; 17]);
        ring.finish(&[99; 17]);
    });
    assert_eq!(ring.len(), 25);
    assert_eq!(&ring.as_slices().0[8..], &[42; 17]);
}

#[test]
fn allocates_one_buffer() {
    let plan = Plan::<17>::new(NonZero::new(32).expect("capacity")).expect("ring plan");
    let failed = Tracker::assert_idle(|| Tracker::fail_after(0, || Ring::try_new(plan)));
    assert!(matches!(failed, Err(alloc::Exhausted)));
    let (created, counts) = Tracker::measure(|| Ring::try_new(plan));
    let ring = created.expect("ring allocation");
    assert_eq!(counts, [1, 49, 0, 0]);
    let release = Tracker::begin();
    assert_eq!(ring.len(), 0);
    drop(ring);
    release.assert_freed(1, 49);
}

#[test]
fn window_keeps_regions() {
    let at = NonZero::new(2).expect("nonzero offset");
    let mut short = [0, 1, 2, 3, 4, 5];
    assert!(scope::Window::<2, 3>::try_at(&mut short, at).is_none());
    assert_eq!(short, [0, 1, 2, 3, 4, 5]);

    let mut bytes = [0, 1, 2, 3, 4, 5, 6, 7];
    let mut window = scope::Window::<2, 3>::try_at(&mut bytes, at).expect("complete sample");
    let (first, number, sample) = window.parts();
    *first = 9;
    *number = [10, 11];
    assert_eq!(sample, &[4, 5, 6]);
    let (head, body) = window.split(U64::<0, 1>::mask(0));
    assert_eq!(head, &[9, 1, 10]);
    assert_eq!(body, &[11, 4, 5, 6, 7]);
    head[1] = 12;
    body[0] = 13;
    assert_eq!(bytes, [9, 12, 10, 13, 4, 5, 6, 7]);

    let mut exact = [0; 3];
    let mut window =
        scope::Window::<2, 0>::try_at(&mut exact, NonZero::<usize>::MIN).expect("exact window");
    let (first, number, _) = window.parts();
    *first = 1;
    *number = [2, 3];
    let (head, body) = window.split(U64::<0, 1>::mask(1));
    assert_eq!(head, &[1, 2, 3]);
    assert!(body.is_empty());
}

fn mask_packet<O: scope::Output<3>>(
    mut draft: scope::Draft<O, 4, 3>,
    plain: &[u8],
    mask: &[u8],
    expected: &[u8; 3],
) -> O::Full {
    let position = U64::<0, 3>::mask((mask.len() - 2) as u64);
    let (header, body) = draft.split(position);
    assert_eq!(header, &plain[..mask.len()]);
    assert_eq!(body, &plain[mask.len()..]);
    body.make_ascii_uppercase();
    let mut packet = draft.tail(b"tag");
    let mut window = packet.window();
    let (first, number, sample) = window.prefix(position);
    assert_eq!(sample, expected);
    *first = mask[0];
    number.copy_from_slice(&mask[1..]);
    packet.into_inner()
}

#[test]
fn stages_packet() -> Result<(), &'static str> {
    use std::mem::MaybeUninit;

    let at = NonZero::<usize>::MIN;
    let mut storage = [MaybeUninit::uninit(); 12];
    let mut len = 0;
    for publish in [false, true] {
        let mut out = write::raw::Spare::from_parts(&mut storage, &mut len)
            .try_tail::<3>(6)
            .map_err(|_| "reserve")?;
        assert_eq!(out.write(b"_HNab"), 5);
        let Err(mut out) = scope::Draft::<_, 4, 3>::try_at(out, 1, at) else {
            return Err("short prefix");
        };
        assert_eq!(out.write(b"c"), 1);
        let draft = scope::Draft::<_, 4, 3>::try_at(out, 1, at).map_err(|_| "prefix")?;
        let out = mask_packet(draft, b"HNabc", b"hn", b"tag");
        assert_eq!(out.as_ref(), b"_hnABCtag");
        if publish {
            write::Commit::commit(out);
        }
        assert_eq!(len, if publish { 9 } else { 0 });
    }
    Ok(())
}

#[test]
fn joins_packet() {
    let at = NonZero::<usize>::MIN;
    let mut frame = *b"H1234abc...";
    for short in [2, 7] {
        assert!(scope::Draft::<_, 4, 3>::try_at(&mut frame[..short], 0, at).is_err());
    }
    for width in 1..=4 {
        let mask = &b"H****"[..=width];
        for (end, expected) in [(5, b"tag"), (6, b"Ata"), (8, b"ABC")] {
            let mut bytes = frame;
            let draft =
                scope::Draft::<_, 4, 3>::try_at(&mut bytes[..end + 3], 0, at).expect("exact");
            let bytes = mask_packet(draft, &frame[..end], mask, expected);
            assert_eq!(&bytes[..=width], mask);
            assert_eq!(&bytes[width + 1..end], &b"H1234ABC"[width + 1..end]);
            assert_eq!(&bytes[end..], b"tag");
        }
    }
}
