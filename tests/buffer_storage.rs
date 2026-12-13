pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem, num::NonZero, pin};

use common::{
    alloc::system::Tracker,
    buffer::{
        domain::Capacity,
        provided::{Fixed, Item, scope::Scoped as _},
    },
};
use o3::{
    alloc,
    buffer::{
        self, Residency as _, resident,
        storage::{self, Exact, Owned, Shared, alloc::Error::Allocation, provided},
        write::{Commit, Sink as _, SpareExt as _},
    },
};

#[test]
fn keeps_vec_owner() {
    let mut source = Vec::with_capacity(64);
    let bytes = b"retained input";
    source.extend_from_slice(bytes);
    let pointer = source.as_ptr();
    let capacity = source.capacity();
    let result = Tracker::assert_idle(|| Tracker::fail_after(0, || Shared::try_from(&mut source)));
    assert!(matches!(result, Err(alloc::Exhausted)));
    assert_eq!((source.as_ptr(), source.capacity()), (pointer, capacity));
    assert_eq!(source, bytes);

    let (shared, created) = Tracker::measure(|| Shared::try_from(&mut source).expect("retry"));
    assert_eq!(created, [1, 3 * size_of::<usize>(), 0, 0]);
    assert_eq!(source.capacity(), 0);
    assert_eq!(shared.as_ref(), bytes);
    assert_eq!(shared.as_ref().as_ptr(), pointer);
    assert_eq!(shared.resident(), capacity);
    let plain = Tracker::assert_idle(|| shared.try_clone()).expect("retain vector");
    let plain = Tracker::assert_idle(|| plain.project(2..6)).expect("interior");
    assert_eq!(plain.as_ref().as_ptr(), pointer.wrapping_add(2));
    assert_eq!(plain.resident(), capacity);
    let scoped = Shared::<resident::State<'_>>::from(shared);
    let held = Tracker::assert_idle(|| scoped.try_clone()).expect("retain scoped");
    assert_eq!(held.resident(), capacity);
    Tracker::assert_idle(move || {
        assert_eq!(plain.as_ref(), &scoped.as_ref()[2..6]);
        drop(plain);
    });
    let release = Tracker::begin();
    assert_eq!(held.as_ref(), bytes);
    assert_eq!(held.as_ref().as_ptr(), pointer);
    drop(held);
    release.assert_freed(2, capacity + created[1]);
}

#[test]
fn retries_text_admission() {
    let mut source = String::from("한글 input");
    let pointer = source.as_ptr();
    let capacity = source.capacity();
    let result =
        Tracker::assert_idle(|| Tracker::fail_after(0, || storage::Str::try_from(&mut source)));
    assert!(matches!(result, Err(alloc::Exhausted)));
    assert_eq!((source.as_ptr(), source.capacity()), (pointer, capacity));
    assert_eq!(source, "한글 input");
    let owner = storage::Str::try_from(&mut source).expect("the valid text can retry");
    assert_eq!(owner.as_bytes().as_ptr(), pointer);
    assert_eq!(owner.as_str(), "한글 input");
    assert_eq!(source.capacity(), 0);
}

#[test]
fn admits_text() {
    use o3::buffer::bytes::bounded::{Text, Value};

    let input = Value::from(b"\xc3\xa9\0abc\0\xff");
    let (left, right) = input.split_once(0).expect("first delimiter");
    assert!(left.split_once(0).is_none());
    let text = Text::try_from(left).expect("valid field");
    assert_eq!(text.as_str(), "é");
    assert!(Text::<2>::try_str(text.as_str()).is_some());
    assert!(Text::<1>::try_str(text.as_str()).is_none());
    let error = Text::try_from(right).err().expect("invalid second field");
    assert_eq!((error.valid_up_to(), error.error_len()), (4, Some(1)));
}

#[test]
fn text_admission_ascii() {
    const SET: u128 = 1 | (1 << b'a') | (1 << 127);
    assert_eq!(storage::Str::try_ascii::<SET>(b""), Ok(""));
    for byte in 0..=u8::MAX {
        let bytes = [b'a', byte];
        let result = storage::Str::try_ascii::<SET>(&bytes);
        if matches!(byte, 0 | b'a' | 127) {
            let text = result.expect("admitted");
            assert!(std::ptr::eq(text.as_bytes(), bytes.as_slice()));
        } else {
            assert_eq!(result, Err((1, byte)));
        }
    }
}

#[test]
fn text_admission_inline() {
    use buffer::{bytes::bounded::Value, storage::text::Ascii};

    Capacity(253).rejects(Ascii::<253>::try_new(254), 254);
    let mut output = Ascii::<253>::try_new(4).expect("room");
    {
        let mut slots = output.slots();
        let label = slots.next().expect("label");
        let dot = slots.next().expect("dot");
        let rejected = slots.next().expect("invalid");
        assert_eq!(label.try_lower::<{ 1 << b'A' }>(b'A'), Ok(()));
        assert_eq!(dot.try_lower::<{ 1 << b'.' }>(b'.'), Ok(()));
        assert_eq!(rejected.try_lower::<{ u128::MAX }>(0xff), Err(0xff));
    }
    let name = output.finish();
    assert_eq!(name.as_str(), "a.\0\0");
    let bounded = Value::<&[u8], 253>::from(&name);
    assert!(std::ptr::eq(bounded.as_slice(), name.as_bytes()));
}

#[test]
fn text_admission_join() {
    use storage::text::{Join, JoinError};

    let mut empty = Vec::new();
    assert!(matches!(
        Tracker::fail_after(0, || Join::try_new(&mut empty, b"a")),
        Err(JoinError::Allocation(alloc::Error::Exhausted))
    ));
    assert!(empty.is_empty());

    for bytes in [
        "aé글🦀z".as_bytes(),
        b"a\xc3\xa9\xff",
        b"a\xe2\x82!",
        b"a\xf0\x90\x80!",
        b"a\xf0\x90\x80",
    ] {
        let expected = str::from_utf8(bytes);
        for split in 0..=bytes.len() {
            let (prefix, tail) = bytes.split_at(split);
            let mut head = prefix.to_vec();
            match expected {
                Ok(text) => {
                    assert!(Join::try_new(&mut head, tail).is_ok());
                    assert_eq!(head, prefix);
                    let pointer = head.as_ptr();
                    let joined = Join::try_new(&mut head, tail).expect("retry").commit();
                    assert_eq!(joined, text);
                    assert_eq!(joined.as_ptr(), pointer);
                    assert!(head.is_empty());
                }
                Err(reason) => {
                    let Err(JoinError::Text { valid, error }) =
                        Tracker::fail_after(0, || Join::try_new(&mut head, tail))
                    else {
                        panic!("expected text error before reserve");
                    };
                    assert_eq!((valid, error), (reason.valid_up_to(), reason.error_len()));
                    assert_eq!(head, prefix);
                }
            }
        }
    }
}

#[test]
fn detaches_empty_borrow() {
    let detached = {
        let input = *b"abcdef";
        let source = Shared::<resident::State<'_>>::from(&input[1..5]);
        let source = Tracker::assert_idle(|| source.try_detach())
            .err()
            .expect("nonempty borrow");
        assert_eq!(source.as_ref(), b"bcde");
        assert_eq!(source.as_ref().as_ptr(), input[1..5].as_ptr());

        let empty = source.project(2..2).expect("empty interior");
        Tracker::assert_idle(|| empty.try_detach()).expect("detach")
    };
    assert!(detached.as_ref().is_empty());
}

#[test]
fn denial_keeps_capacity() {
    Capacity(6).scope(|budget| {
        let Err(resident::AllocError::Budget(error)) =
            Tracker::assert_idle(|| resident::Exact::try_slices(budget.any(), [b"payload"]))
        else {
            panic!("budget refusal");
        };
        let (need, spare) = error.into_parts();
        assert_eq!((need.get(), spare), (7, 6));
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn exhaustion_refunds() {
    Capacity(7).scope(|budget| {
        let budget = budget.any();
        let fields = ["text".as_bytes(), "글".as_bytes()];
        let result = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || resident::Exact::try_slices(budget, fields))
        });
        assert_eq!(
            result.err(),
            Some(resident::AllocError::Exhausted(alloc::Exhausted))
        );
        assert_eq!(budget.resident(), 0);
        let ((), activity) = Tracker::measure(|| {
            let exact = resident::Exact::try_slices(budget, fields)
                .expect("the refunded budget must admit the retry");
            let address = exact.as_ref().as_ptr();
            let text = unsafe { buffer::raw::Source::into_str(exact) };
            let held = text.try_clone().expect("second owner");
            drop(text);
            assert_eq!(held.as_str(), "text글");
            assert_eq!(held.as_bytes().as_ptr(), address);
            assert_eq!(budget.resident(), 7);
        });
        assert_eq!(activity, [1, 16 + 7, 1, 16 + 7]);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn plain_copy_owns_once() {
    let result = Tracker::assert_idle(|| Tracker::fail_after(0, || Exact::try_copy(b"payload")));
    assert_eq!(
        result.err(),
        Some(storage::AllocError::Alloc(Allocation(alloc::Exhausted)))
    );
    let (exact, [count, size, frees, _]) =
        Tracker::measure(|| Exact::try_copy(b"payload").expect("copy"));
    assert_eq!((count, frees), (1, 0));
    assert_eq!(exact.as_ref(), b"payload");
    let pointer = exact.as_ref().as_ptr();
    let shared = Tracker::assert_idle(|| exact.into_shared());
    let held = Tracker::assert_idle(|| shared.try_clone()).expect("retain");
    Tracker::assert_idle(move || {
        assert_eq!(shared.as_ref().as_ptr(), pointer);
        drop(shared);
    });
    let release = Tracker::begin();
    assert_eq!(held.as_ref(), b"payload");
    assert_eq!(held.as_ref().as_ptr(), pointer);
    drop(held);
    release.assert_freed(1, size);
}

#[test]
fn build_transfers() {
    for bytes in [b"four".as_slice(), b"exact"] {
        let (result, [count, size, frees, freed]) = Tracker::measure(|| {
            let mut owner = Owned::try_with(5).expect("owner");
            owner.write_slice(bytes).expect("prefix");
            Exact::try_from(owner)
        });
        assert_eq!(count, 1);
        if bytes.len() < 5 {
            Capacity(bytes.len()).rejects(result, 5);
            assert_eq!((frees, freed), (1, size));
            continue;
        }
        let exact = result.expect("full owner");
        assert_eq!(frees, 0);
        assert_eq!((exact.as_ref(), exact.resident()), (bytes, 5));
        let pointer = exact.as_ref().as_ptr();
        let shared = Tracker::assert_idle(|| exact.into_shared());
        let release = Tracker::begin();
        assert_eq!(shared.as_ref().as_ptr(), pointer);
        drop(shared);
        release.assert_freed(1, size);
    }
}

#[test]
fn empty_exact_is_free() {
    Tracker::assert_idle(|| {
        let copy = Tracker::fail_after(0, || Exact::try_copy(&[]));
        let writer = Tracker::fail_after(0, || Exact::try_from(Owned::<()>::default()));
        for exact in [copy.expect("empty copy"), writer.expect("empty owner")] {
            assert!(exact.as_ref().is_empty());
        }
    });
    assert_eq!(size_of::<Option<Exact>>(), size_of::<usize>() * 2);
}

#[test]
fn bind_keeps_edge() {
    let (plain, [count, size, frees, _]) =
        Tracker::measure(|| Exact::try_copy(b"plain").expect("copy"));
    assert_eq!((count, frees), (1, 0));
    let pointer = plain.as_ref().as_ptr();
    let bound = Tracker::assert_idle(|| resident::Exact::from_plain(plain));
    let held = Tracker::assert_idle(|| bound.try_clone()).expect("retain");
    Tracker::assert_idle(move || assert_eq!(held.as_ref(), b"plain"));
    let release = Tracker::begin();
    assert_eq!(bound.into_shared().as_ref().as_ptr(), pointer);
    release.assert_freed(1, size);
}

#[test]
fn compact_retries() {
    Capacity(16).scope(|budget| {
        let budget = budget.any();
        let mut owner = Owned::try_allocate(budget, 16).expect("resident");
        let mut spare = owner.spare();
        assert_eq!(spare.write(b"payload"), 7);
        Commit::commit(spare);
        let pointer = owner.as_ptr();
        let result = Tracker::assert_idle(|| Tracker::fail_after(0, || owner.try_compact()));
        assert_eq!(result, Err(alloc::Exhausted));
        assert_eq!(owner.as_ptr(), pointer);
        assert_eq!(&owner[..], b"payload");
        assert_eq!((owner.capacity(), budget.resident()), (16, 16));
        let ((), [count, size, frees, old]) =
            Tracker::measure(|| owner.try_compact().expect("retry"));
        assert_eq!((count, frees, old - size), (1, 1, 9));
        assert_eq!((owner.capacity(), budget.resident()), (7, 7));
        let pointer = owner.as_ptr();
        let shared = Tracker::assert_idle(|| Shared::<resident::State<'_>>::from(owner));
        let release = Tracker::begin();
        assert_eq!(shared.as_ref(), b"payload");
        assert_eq!(shared.as_ref().as_ptr(), pointer);
        drop(shared);
        release.assert_freed(1, size);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn fixed_drop() {
    let drops = Cell::new(Some(0));
    let one = NonZero::<u32>::MIN;
    let mut arena = provided::raw::Arena::<_, _, ()>::try_allocate(one)
        .expect("fixed arena")
        .initialize(Fixed {
            len: 1,
            resident: one,
        });
    arena.scope(pin::Pin::new(&mut ()), |_, root, _| {
        let vacant = root.try_vacant().expect("vacancy");
        let item = Item::try_new(b"x", &drops).expect("item");
        // SAFETY: the item matches the fixed context's one-byte extent and ceiling.
        mem::forget(unsafe { buffer::raw::Fixed::insert(vacant, item) });
        assert_eq!(drops.get(), Some(0));
    });
    assert_eq!(drops.get(), Some(1));
    let context = arena.context();
    assert_eq!((context.len, context.resident), (1, one));
    assert_eq!(arena.capacity(), one);
    drop(arena);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn exact_drop() {
    let drops = Cell::new(Some(0));
    let mut arena = provided::raw::Arena::<Item>::try_allocate(NonZero::<u32>::MIN)
        .expect("exact arena")
        .initialize(());
    arena.scope(pin::Pin::new(&mut ()), |_, root, _| {
        let vacant = root.vacant().expect("vacancy");
        let item = Item::try_new(b"x", &drops).expect("item");
        mem::forget(vacant.try_insert(item, 1).expect("insert"));
        assert_eq!(drops.get(), Some(0));
    });
    assert_eq!(drops.get(), Some(1));
    drop(arena);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn nonempty_split_bounds() {
    let full = b"abcd".as_slice();
    let one = b"a".as_slice();
    for (input, limit, front, back) in [
        (full, 1, one, Some(b"bcd".as_slice())),
        (full, 4, full, None),
        (full, 9, full, None),
        (one, 1, one, None),
    ] {
        let source = Shared::<resident::State<'_>>::from(input);
        let mut head = storage::NonEmpty::try_new(source).expect("nonempty");
        let limit = NonZero::new(limit).expect("positive");
        let rest = head.try_split(limit).expect("split");
        assert_eq!((&*head, rest.as_deref()), (front, back));
    }

    let mut head = Shared::try_copy(full).expect("heap source");
    let pointer = head.as_ref().as_ptr();
    let tail = buffer::raw::Retained::try_split(&mut head, 0)
        .expect("retain tail")
        .expect("whole tail");
    assert!(head.is_empty());
    drop(head);
    assert_eq!(&*tail, b"abcd");
    assert_eq!(tail.as_ptr(), pointer);
}

#[test]
fn joins_text_fields() {
    use buffer::{
        bytes::bounded::{Text, Value},
        storage::{alloc::Error::Budget, text::Fields},
    };

    let word = Text::<3>::try_str("글").expect("exact field");
    let plain = Fields::new([word]).try_owned().expect("plain copy");
    assert_eq!(plain.as_str(), "글");
    Capacity(5).scope(|budget| {
        let budget = budget.any();
        let Err(Budget(error)) = Fields::new([word; 2]).try_join(budget, 7u32) else {
            panic!("expected budget refusal");
        };
        let (need, spare) = error.into_parts();
        assert_eq!((need.get(), spare), (6, 5));
        assert_eq!(budget.resident(), 0);

        for (input, first, last) in [
            ("é\0글", "é", "글"),
            ("\0글", "", "글"),
            ("é\0", "é", ""),
            ("\0", "", ""),
        ] {
            let bytes = Value::<&[u8]>::prefix(input.as_bytes());
            let (left, right) = bytes.split_once(0).expect("delimiter");
            let values = [left, right].map(|field| Text::try_from(field).expect("text"));
            let fields = Fields::new(values);
            let len = first.len() + last.len();
            assert_eq!(fields.len() as usize, len);
            assert_eq!(fields.is_empty(), len == 0);
            let joined = fields.try_join(budget, 42u32).expect("resident join");
            assert_eq!(joined.parts(), (first, last));
            assert_eq!(*joined.data(), 42);
            assert_eq!(joined.len(), len);
            assert_eq!(joined.is_empty(), len == 0);
            assert_eq!(budget.resident(), len);
            drop(joined);
            assert_eq!(budget.resident(), 0);
        }
    });
}
