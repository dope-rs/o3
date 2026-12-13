use std::num::NonZero;

use o3::{
    buffer::{bytes::window::reserve, storage::inline::Prefix, write::Sink as _},
    depot::array::Len,
};

#[test]
fn paired_admission() {
    let plan = reserve::Plan::<1>::new(NonZero::new(4).expect("capacity")).expect("plan");
    let mut ring = reserve::Ring::try_new(plan).expect("ring");
    assert!(ring.try_pair::<2>(usize::MAX, [&[], &[]]).is_none());
    assert!(ring.try_pair::<2>(2, [&[], b"x"]).is_none());
    let grant = ring
        .try_pair::<2>(0, [b"ab", b"cd"])
        .expect("room")
        .limit(NonZero::<usize>::MIN);
    assert_eq!(grant.len(), 1);
    let empty = ring.try_pair::<2>(2, [&[], &[]]).expect("header");
    assert!(empty.is_empty());
    empty.limit(NonZero::<usize>::MIN).commit(*b"xy");
    assert_eq!(ring.as_slices(), (&b"xy"[..], &[][..]));
}

#[test]
fn paired_wrap() {
    let plan = reserve::Plan::<2>::new(NonZero::new(8).expect("capacity")).expect("plan");
    let mut ring = reserve::Ring::try_new(plan).expect("ring");
    reserve::Append::try_new(&mut ring, [b"abcdefgh"], 8)
        .expect("prefix")
        .commit();
    reserve::Prefix::new(&mut ring, 6).commit();
    let pair = ring.try_pair::<2>(1, [b"ij", b"kl"]).expect("room");
    assert_eq!(pair.len(), 4);
    let grant = pair.limit(NonZero::<usize>::MAX);
    assert_eq!(grant.len(), 3);
    grant.commit(*b"XY");
    ring.finish(b"!?");
    assert_eq!(ring.as_slices(), (&b"ghXY"[..], &b"ijk!?"[..]));
}

#[test]
fn commits_inline() {
    assert_eq!(size_of::<Prefix<5, 1>>(), 7);
    assert_eq!(size_of::<Prefix<5>>(), 6);
    let word = size_of::<usize>();
    assert_eq!(size_of::<reserve::Pair<1, 1>>(), 6 * word);
    assert_eq!(
        size_of::<reserve::Pair<1, 1, 0, reserve::Granted>>(),
        5 * word
    );
    let plan = reserve::Plan::<1>::new(NonZero::new(7).expect("capacity")).expect("plan");
    let mut ring = reserve::Ring::try_new(plan).expect("ring");
    reserve::Append::try_new(&mut ring, [b"abcdef"], 7)
        .expect("prefix")
        .commit();
    reserve::Prefix::new(&mut ring, 5).commit();
    let mut source = Prefix::<5, 1>::new();
    source
        .try_write(Len::exact::<5>(), |mut out| out.write_slice(b"abcde"))
        .expect("message");
    assert!(ring.try_inline::<1, _>(5, &mut source).is_none());
    let credit = NonZero::new(3).expect("credit");
    let grant = ring
        .try_inline::<1, _>(0, &mut source)
        .expect("room")
        .limit(credit);
    assert_eq!(grant.len(), 3);
    assert_eq!(source.as_ref(), b"abcde");
    assert_eq!(ring.as_slices(), (&b"f"[..], &[][..]));
    ring.try_inline::<1, _>(0, &mut source)
        .expect("partial")
        .limit(credit)
        .commit(*b"1");
    assert_eq!(source.as_ref(), b"de");
    assert_eq!(ring.as_slices(), (&b"f1a"[..], &b"bc"[..]));
    reserve::Prefix::new(&mut ring, 3).commit();
    ring.try_inline::<1, _>(0, &mut source)
        .expect("suffix")
        .limit(NonZero::<usize>::MAX)
        .commit(*b"2");
    assert!(source.as_ref().is_empty());
    assert_eq!(ring.as_slices(), (&b"bc2de"[..], &[][..]));
    source
        .try_spare(Len::exact::<2>(), |mut out| {
            out.write(b"xy");
            out.try_complete()
        })
        .expect("replace");
    assert_eq!(source.as_ref(), b"xy");
}
