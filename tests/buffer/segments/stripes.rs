use std::num::NonZero;

use o3::{
    base::{
        Either::{Left, Right},
        cell::region,
    },
    buffer::{
        Residency,
        bytes::scope,
        hold::Charge,
        raw::Scatter as _,
        resident,
        segments::{
            self,
            scatter::{Backing, Stripes, Take},
        },
        storage::Shared,
    },
};

#[test]
fn mixed_stripe_suffixes() -> Result<(), &'static str> {
    let spans = [
        Left(Backing::Owned(b"abcd".to_vec())),
        Right(NonZero::new(2)),
        Right(NonZero::new(1)),
        Right(None),
    ];
    let width = NonZero::new(4).expect("width");
    let source = Stripes::try_new(spans, Box::new(*b"ij__efgh"), width, 10)
        .map_err(|_| "recovered spans")?;
    let wire = b"abcdefghij";
    assert_eq!(source.charge(), Charge::from_commit(10, 12, 2));
    for offset in 0..=wire.len() {
        for limit in 0..=wire.len() + 1 {
            let mut cursor = source.cursor::<2>(offset).ok_or("offset")?;
            let mut at = offset;
            let end = wire.len().min(offset + limit);
            for chunk in Take::<_, 3>::new(&mut cursor, limit) {
                let next = end.min(at + 2).min(at + width.get() - at % width);
                assert_eq!(chunk.bytes(), &wire[at..next]);
                at = next;
            }
            assert_eq!(at, end);
            assert!(
                Take::<_, 1>::new(&mut cursor, usize::MAX)
                    .map(|chunk| chunk.bytes())
                    .eq(wire[end..].chunks(1))
            );
            assert_eq!(cursor.remaining(), 0);
        }
    }
    assert!(source.cursor::<2>(wire.len() + 1).is_none());
    assert_eq!(&*source.into_parts().1, b"ij__efgh");

    let spans = [
        Left(Shared::<resident::State<'_>>::from(&b"abcd"[..])),
        Right(NonZero::new(1)),
        Left(Shared::try_copy(b"ij__").map_err(|_| "retained")?.into()),
    ];
    let mixed =
        Stripes::try_new(spans, Box::new(*b"efgh"), width, 10).map_err(|_| "mixed residency")?;
    assert_eq!(mixed.len(), wire.len());
    assert_eq!(mixed.charge(), Charge::from_commit(6, 8, 2));

    for (len, received, rank, expected) in [
        (9, 4, 1, (3, 2)),
        (6, 3, 1, (4, 3)),
        (6, 4, 2, (2, 1)),
        (6, 4, 0, (2, 0)),
    ] {
        let owner = Shared::try_copy(&b"abcd"[..received]).map_err(|_| "owner")?;
        let bytes: Box<[u8]> = Box::new(*b"ef____");
        let original = (owner.as_ref().as_ptr(), bytes.as_ptr());
        let spans = [Left(owner), Right(NonZero::new(rank))];
        let rejected = Stripes::try_new(spans, bytes, width, len)
            .err()
            .ok_or("admitted")?;
        let (([Left(owner), Right(mark)], bytes), segments::Error::Boundary(cause)) =
            rejected.into_parts()
        else {
            return Err("owners");
        };
        let (required, room) = cause.into_parts();
        assert_eq!((required.get(), room), expected);
        assert_eq!(mark, NonZero::new(rank));
        assert_eq!((owner.as_ref().as_ptr(), bytes.as_ptr()), original);
    }
    Ok(())
}

#[test]
fn scoped_receive_backing() {
    for mut backing in [
        Backing::Owned(b"abcd".to_vec()),
        Backing::Compact(Shared::try_copy(b"abcd").expect("compact")),
        Backing::Retained(Shared::try_copy(b"abcd").expect("retained").into()),
    ] {
        let owned = matches!(backing, Backing::Owned(_));
        let address = backing.as_ref().as_ptr().wrapping_add(usize::from(!owned));
        let resident = backing.resident();
        let drained = if owned { resident } else { 0 };
        for (expected, charge) in [(b"bc".as_slice(), resident), (b"", drained)] {
            region::Seed::scope(&mut backing, |seed, source| {
                let owner = scope::Owner::new(source, seed);
                let end = owner.as_ref().len() - 1;
                let range =
                    scope::Source::select(owner.view(), &owner.as_ref()[1..end]).expect("range");
                owner.project(range);
            });
            assert_eq!(backing.as_ref(), expected);
            assert_eq!(backing.resident(), charge);
            if !expected.is_empty() {
                assert_eq!(backing.as_ref().as_ptr(), address);
            }
        }
    }
}
