pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{
    cell::Cell,
    collections::hash_map::DefaultHasher,
    hash::{Hash as _, Hasher as _},
    hint,
    num::NonZero,
    ops::ControlFlow::{Break, Continue},
    pin::Pin,
};

use common::{
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::{Item, scope::Scoped as _},
    },
};
use o3::{
    alloc,
    buffer::{
        bytes::bounded::Value,
        storage::{
            Str,
            inline::{Bytes, CAPACITY, Fill},
            provided,
            text::{Parts, Suffix, Terminated},
        },
        write::Sink as _,
    },
};

#[test]
fn fills_at_capacity() {
    let mut bytes = [b'x'; CAPACITY];
    bytes[0] = b'a';
    let mut inline = Bytes::<CAPACITY>::new();
    let (fill, first) =
        Fill::new(&mut inline).write::<{ CAPACITY - 1 }, 1>(Value::prefix(&bytes[..1]));
    fill.finish(b"x".into());
    assert_eq!(first, b"a");
    inline.write_slice(&bytes[2..]).expect("remaining capacity");

    assert_eq!(inline.as_ref(), bytes);
    assert_eq!(size_of::<Bytes>(), CAPACITY + 1);
    Capacity(CAPACITY).rejects(
        Bytes::<CAPACITY>::from_slice(&[0; CAPACITY + 1]),
        CAPACITY + 1,
    );

    let mut wide = Bytes::<514, u16>::new();
    wide.write_slice(&[b'x'; 513]).expect("prefix");
    wide.write_byte(b'y').expect("last byte");
    assert_eq!(wide.len(), 514);
    assert!(!wide.is_empty());
    assert_eq!(wide.as_ref()[513], b'y');
    assert_eq!(size_of::<Bytes<514, u16>>(), 516);
    for extra in [inline.write_byte(0), wide.write_byte(0)] {
        Capacity(0).rejects(extra, 1);
    }
}

#[test]
fn truncates_text() {
    type Text = Str<Bytes<4, usize>>;

    assert!(Text::default().is_empty());
    let full = Text::prefix("é猫");
    let copy = full.clone();
    assert_eq!(full.as_str(), "é");
    assert_eq!(copy.as_str(), full.as_str());
}

#[test]
fn text_admission_parts() {
    let slash = NonZero::new(b'/').expect("separator");
    let input = b"a/b\0:c".as_slice();
    assert_eq!(Terminated::try_part(input), Err(3));
    let mut parts = Parts::new(input);
    for (stop, offset) in [(b':', 4), (b'/', 1), (0, 3)] {
        assert_eq!(parts.next_part(slash, Some(stop)), Break(offset));
    }
    let first = Terminated::try_part(b"a").expect("first");
    assert_eq!(parts.next_part(slash, None), Continue(Ok((first, true))));
    let mut parts = parts.finish().err().expect("unscanned tail");
    assert_eq!(parts.next_part(slash, None), Continue(Err(3)));
    assert_eq!(parts.next_part(slash, Some(b':')), Break(4));
    assert!(parts.finish().is_err());

    let mut parts = Parts::new(b"\xff/".as_slice());
    let suffix = Terminated::try_part(b"\xff").expect("binary");
    for expected in [(suffix, true), (&[], false)] {
        assert_eq!(parts.next_part(slash, None), Continue(Ok(expected)));
    }
    let base = parts.finish().expect("complete").into_part();
    let name = Terminated::try_copy(base, Suffix::try_new(suffix).expect("byte")).expect("copy");
    let owned = Terminated::from(name.into_boxed());
    assert!(!owned.has_suffix());
    assert_eq!(owned.as_c_str().to_bytes_with_nul(), b"\xff/\xff\0");
}

#[test]
fn text_admission_suffix() {
    let bytes = Terminated::try_part(&[b'x'; 256]).expect("component");
    Capacity(255).rejects(Suffix::try_new(bytes), 256);
    let suffix = Suffix::try_new(&bytes[..255]).expect("maximum");
    let mut parts = Parts::new(b"log".to_vec());
    let base = Terminated::try_part(b"log").expect("base");
    assert_eq!(
        parts.next_part(NonZero::new(b'/').expect("separator"), None),
        Continue(Ok((base, false)))
    );
    let clean = parts.finish().expect("complete");
    let original = clean.as_part().as_ptr();
    let (clean, error) = Tracker::fail_after(0, || Terminated::try_append(clean, suffix))
        .err()
        .expect("growth")
        .into_parts();
    assert_eq!(error, alloc::Error::Exhausted);
    assert_eq!(clean.as_part().as_ptr(), original);
    let mut name = Terminated::try_append(clean, suffix).expect("retry");
    assert!(name.has_suffix());
    let short = Suffix::try_new(&base[..1]).expect("replacement");
    name.try_suffix(short).expect("shorten");
    Capacity(1).rejects(name.try_suffix(suffix), 255);
    assert_eq!(name.as_c_str().to_bytes_with_nul(), b"logl\0");
    let restored = name.into_base();
    assert_eq!(restored.as_part(), base);
    let pointer = restored.as_part().as_ptr().cast::<u8>();
    let mut name = Terminated::try_append(restored, short).expect("reuse");
    assert_eq!(name.as_c_str().to_bytes().as_ptr(), pointer);
    name.try_suffix(Suffix::try_new(&[]).expect("empty"))
        .expect("remove");
    assert!(!name.has_suffix());
    assert_eq!(name.as_c_str().to_bytes_with_nul(), b"log\0");
}

#[test]
fn converts_bounded_prefix() {
    let prefix = Value::<&[u8], 3>::try_from(b"abc".as_slice()).expect("exact");
    assert_eq!(Bytes::<3>::from(prefix).as_ref(), b"abc");
    Capacity(2).rejects(Value::<&[u8], 2>::try_from(b"abc".as_slice()), 3);

    let bytes = *b"0123456789abcdef\r\n";
    let mut source = bytes.into_iter();
    for skip in 0..=bytes.len() {
        let value = Tracker::assert_idle(|| Bytes::<18, u16>::from(Value::from(&source)));
        assert_eq!(value.as_ref(), &bytes[skip..]);
        assert_eq!(source.next(), bytes.get(skip).copied());
    }
}

#[test]
fn compares_active_prefix() {
    let [(mut first, left), (mut second, right)] = [b"abc", b"axy"].map(|source| {
        let mut bytes = Bytes::<8>::from_slice(source).expect("fits");
        bytes.truncate(1);
        let mut hash = DefaultHasher::new();
        bytes.hash(&mut hash);
        (bytes, hash.finish())
    });
    let copied = first;
    assert_eq!(copied.as_ref(), b"a");
    assert_eq!(first, second);
    assert_eq!(left, right);
    assert_ne!(first.backing_mut(), second.backing_mut());
}

#[test]
fn publishes_exact_region() {
    let mut bytes = Bytes::<8>::new();
    for (input, commit) in [(b"ab", true), (b"zz", false)] {
        let mut append = bytes.try_reserve(input.len()).expect("fits");
        append.as_mut().copy_from_slice(input);
        if commit {
            append.commit();
        }
        assert_eq!(bytes.as_ref(), b"ab");
    }

    let mut append = bytes.fit(hint::black_box(usize::MAX));
    append.as_mut().copy_from_slice(b"cdefgh");
    append.commit();
    assert_eq!(bytes.as_ref(), b"abcdefgh");
}

#[test]
fn zeroes_full_backing() {
    let mut bytes = Bytes::<6>::from_slice(b"secret").expect("full");
    bytes.truncate(2);
    bytes.write_slice(&[0; 3]).expect("suffix");
    assert_eq!(bytes.as_ref(), b"se\0\0\0");
    assert_eq!(bytes.available(), 1);

    bytes.backing_mut().fill(0);
    assert_eq!(bytes.backing_mut(), &[0; 6]);
    assert_eq!(bytes.len(), 5);
    bytes.clear();
    assert!(bytes.is_empty());
}

#[test]
fn context_failure_frees() {
    let (result, stats) = Tracker::activity(|| {
        let input = provided::raw::Arena::<u8, ()>::try_allocate(NonZero::<u32>::MIN)?;
        Ok::<_, alloc::Error>(
            input.initialize(hint::black_box(Err::<(), _>(alloc::Error::Overflow))?),
        )
    });
    assert!(matches!(result, Err(alloc::Error::Overflow)));
    assert_eq!(stats.allocations, 1);
    assert_eq!(stats.deallocations, 1);
    assert_eq!(stats.allocated_bytes, stats.deallocated_bytes);
}

#[test]
fn reuses_rejected_slot() {
    let drops = Cell::new(Some(0));
    let mut arena = provided::raw::Arena::<Item, _>::try_allocate(NonZero::<u32>::MIN)
        .expect("single slot")
        .initialize(7_u8);
    let mut buffer = Item::try_new(b"body", &drops).expect("item");
    let pointer = buffer.bytes.as_ptr();
    let measured = Tracker::begin();
    arena.scope(Pin::new(&mut ()), |_, arena, _| {
        assert_eq!(*arena.context(), 7);
        assert_eq!(arena.capacity(), NonZero::<u32>::MIN);
        assert!(arena.vacant().is_some());
        let vacant = arena.vacant().expect("unused slot returned");
        assert!(arena.vacant().is_none());
        assert!(!arena.has_returned());
        buffer.as_mut()[0] = b'B';
        let (buffer, error) = Tracker::assert_idle(|| vacant.try_insert(buffer, 2))
            .err()
            .expect("two-byte ceiling")
            .into_parts();
        assert_eq!((error.projected(), error.resident()), (4, 2));
        assert_eq!(buffer.bytes.as_ptr(), pointer);
        assert_eq!(drops.get(), Some(0));

        let vacant = arena.vacant().expect("rejected slot returned");
        let owner = Tracker::assert_idle(|| vacant.try_insert(buffer, 4)).expect("exact fit");
        assert_eq!(owner.as_slice(), b"Body");
        assert_eq!(owner.as_slice().as_ptr(), pointer);
        drop(owner);
        assert!(arena.has_returned());
        let returned = arena.pop_returned().expect("returned");
        assert_eq!(returned.bytes.as_ptr(), pointer);
        drop(returned);
        assert_eq!(drops.get(), Some(1));
        assert!(arena.vacant().is_some());
    });
    assert_eq!(measured.finish().allocations, 0);
}
