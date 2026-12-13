pub mod common;

use common::alloc::system::Tracker;
use o3::{
    alloc,
    buffer::{
        resident,
        storage::{AllocError, Shared, Str, alloc::Error::Allocation},
    },
    mem::rc,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Source<'a> = Shared<resident::State<'a>>;

#[test]
fn admits_utf8() {
    let mut input = [b'a'; 39];
    for at in [0, 1, 15, 16, 17, 31, 32, 34] {
        input[at..at + 4].copy_from_slice("💬".as_bytes());
        input[at + 4] = 0xff;
        for bytes in [&input[..at], &input[..at + 4]] {
            let text = Str::try_utf8(bytes).expect("valid");
            assert!(std::ptr::eq(text.as_bytes(), bytes));
        }
        for bytes in [&input[..at + 3], &input[..]] {
            let (valid, suffix) = Str::try_utf8(bytes).err().expect("invalid");
            let whole = str::from_utf8(bytes).err().expect("invalid");
            assert_eq!(
                (valid, suffix.error_len()),
                (whole.valid_up_to(), whole.error_len())
            );
        }
        input[at..at + 5].fill(b'a');
    }
    let table = Str::try_table(b"0a-").expect("ascii");
    let digits = [table[0], table[2], table[1]];
    let text = Str::join(&digits);
    assert_eq!(text.as_str(), "0-a");
    assert_eq!(text.as_ptr(), digits.as_ptr().cast());
    assert!(Str::try_table(b"a\xff").is_none());
}

#[test]
fn retains_utf8() -> Result<(), rc::Error> {
    let shared = Shared::try_copy(b"\xff\xc3\xa9\x00").expect("owner");
    let source = Source::from(shared);
    let value = Str::try_utf8(&source.as_ref()[1..3]).expect("field");
    let pointer = value.as_ptr();
    let selected = Tracker::assert_idle(|| Str::try_select(&source, value))?.expect("range");
    assert!(Str::try_select(&source, "é")?.is_none());
    drop(source);
    let copy = Tracker::assert_idle(|| {
        Str::<Shared>::try_from(selected)
            .expect("transfer")
            .try_clone()
    })?;
    assert_eq!((copy.as_str(), copy.as_ptr()), ("é", pointer));

    let input = String::from("a💬z");
    let source = Source::from(&input.as_bytes()[1..5]);
    assert!(Str::try_select(&source, &input[1..])?.is_none());
    let field = Str::try_select(&source, &input[1..5])?.expect("range");
    let rejected = Tracker::fail_after(0, || Str::<Shared>::try_from(field))
        .err()
        .expect("allocation");
    let (field, error) = rejected.into_parts();
    assert_eq!(error, AllocError::Alloc(Allocation(alloc::Exhausted)));
    assert_eq!(field.as_ptr(), source.as_ref().as_ptr());
    let text = Str::<Shared>::try_from(field).expect("retry");
    assert_ne!(text.as_ptr(), source.as_ref().as_ptr());
    drop(source);
    drop(input);
    assert_eq!(text.as_str(), "💬");

    let mut empty = String::with_capacity(64);
    let detached = Str::try_select(&Source::new(), "")?.expect("empty");
    Tracker::fail_after(0, || {
        assert!(
            Str::<Shared>::try_from(detached)
                .expect("detached")
                .is_empty()
        );
        assert!(
            Str::<Shared>::try_from(&mut empty)
                .expect("empty")
                .is_empty()
        );
    });
    assert_eq!(empty.capacity(), 0);
    Ok(())
}
