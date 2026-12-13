use std::num::NonZero;

use o3::{
    base::num::bounded,
    buffer::{
        storage::{Line, range},
        write::Sink,
    },
};

#[test]
fn retains_columns() {
    let source = b"go xyz".as_slice();
    let first = bounded::raw::NonZeroU32::<1, 255>::exact::<3>();
    for (end, mark, invalid, len) in [
        (2, None, 2, 6),
        (7, None, 7, 6),
        (5, NonZero::new(2), 2, 5),
        (5, NonZero::new(6), 6, 5),
    ] {
        let (owner, error) = Line::try_new(source, first, end, mark, ())
            .err()
            .expect("invalid range")
            .into_parts();
        assert!(std::ptr::eq(owner, source));
        assert_eq!(error, range::Error::new(3..invalid, len));
    }
    let line = Line::try_new(source, first, 6, NonZero::new(4), 42).expect("columns");
    let view = line.borrow();
    assert_eq!(view.pair(), (&source[..2], &source[3..]));
    assert!(std::ptr::eq(view.marked().expect("mark").0, &source[4..]));
    let mut owned = view
        .try_snapshot::<16>(NonZero::new(6).expect("capacity"))
        .expect("copy");
    owned.write_slices([b"ab", b"cd"]).expect("grow");
    assert!(owned.write_slice(b"overflow").is_err());
    owned.write_slice(b"ef").expect("resume");
    let view = owned.borrow();
    assert_eq!(**owned.columns(), 42);
    assert_eq!(view.pair(), (&source[..2], &source[3..]));
    assert_eq!(view.marked(), Some((&source[4..], 4)));
    assert_eq!(owned.into_source().as_ref(), b"go xyzabcdef");
    let empty = Line::try_new(source, first, 6, NonZero::new(6), ()).expect("empty");
    assert_eq!(empty.borrow().marked(), Some((&source[6..], 6)));
}
