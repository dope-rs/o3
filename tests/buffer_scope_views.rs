pub mod common;

use common::{alloc::system::Tracker, buffer::provided::Item};
use o3::{
    alloc,
    base::num::bounded::U64,
    buffer::{
        bytes::scope::{Draft, Fixed, Publish, Reserve, Segments, Selection},
        write::Commit,
    },
};
use std::num::NonZero;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_range() {
    Item::try_scope(|mut owner, _, arena| {
        let addr = owner.as_slice().as_ptr();
        let source = owner
            .try_take(NonZero::new(7).expect("length"))
            .expect("loan");
        let at = NonZero::<usize>::MIN.saturating_add(1);
        let source = Fixed::<_, 2, 3>::try_at(source, at.saturating_add(1))
            .err()
            .expect("short sample");
        assert_eq!(source.as_ref(), b"exactly");
        let Ok(mut fixed) = Fixed::<_, 2, 3>::try_at(source, at) else {
            panic!("exact sample")
        };
        let mut window = fixed.window();
        let (first, number, sample) = window.parts();
        *first = b'E';
        number[0] = b'A';
        assert_eq!(sample, b"tly");
        let mut selected = fixed.split(U64::<0, 1>::mask(0));
        let (head, suffix) = selected.parts();
        suffix.make_ascii_uppercase();
        assert_eq!(head, b"ExA");
        selected.try_trim(2).expect("shorter");
        assert_eq!(selected.try_trim(3), Err(2));
        let selected = selected.freeze();
        assert_eq!(selected.source().as_ref().as_ptr(), addr);
        assert_eq!(selected.prefix(), b"x");
        assert_eq!(selected.start(), 3);
        assert_eq!(selected.as_slice(), b"CT");
        let (_, range) = selected.into_parts();
        assert!(!arena.has_returned());
        assert_eq!(
            Selection::try_range(b"abcd", range.clone()).err(),
            Some(b"abcd")
        );
        let rebound = Selection::try_range(b"abcde", range).expect("new prefix");
        assert!(rebound.prefix().is_empty());
        assert_eq!(rebound.as_slice(), b"de");
    })
    .expect("provided source");
}

#[test]
fn segment_views() -> Result<(), &'static str> {
    let mut bytes = Vec::new();
    let mut ranges = Vec::new();
    let mut batch = Segments::new(&mut bytes, &mut ranges);
    assert!(matches!(
        Tracker::fail_after(1, || batch.try_reserve(8)),
        Err(Reserve::Payload(alloc::Error::Exhausted))
    ));
    for (prefix, publish) in [(b"?", false), (b"a", true), (b"b", true)] {
        let mut segment = batch.try_reserve(8).map_err(|_| "segment")?;
        let mut lead = segment.spare();
        assert_eq!(lead.write(prefix), 1);
        Commit::commit(lead);
        let mut out = segment.spare().try_tail::<2>(5).map_err(|_| "tail")?;
        assert_eq!(out.write(b"_H123"), 5);
        let draft = Draft::<_, 3, 2>::try_at(out, 1, NonZero::<usize>::MIN).map_err(|_| "draft")?;
        Publish::publish(draft.tail(b"!!"));
        if publish {
            segment.commit();
        }
    }
    assert!(matches!(
        Tracker::fail_after(0, || batch.try_reserve(8)),
        Err(Reserve::Ranges(alloc::Error::Exhausted))
    ));
    let mut segments = batch.into_iter();
    assert_eq!(segments.len(), 2);
    let first = segments.next().ok_or("first")?;
    let second = segments.next().ok_or("second")?;
    assert!(segments.next().is_none());
    first[0] = b'1';
    second[0] = b'2';
    assert_eq!(first, b"1123!!");
    assert_eq!(second, b"2123!!");
    assert_eq!(bytes, b"a_1123!!b_2123!!");
    assert_eq!(Segments::new(&mut bytes, &mut ranges).into_iter().len(), 0);
    assert!(bytes.is_empty());
    Ok(())
}
