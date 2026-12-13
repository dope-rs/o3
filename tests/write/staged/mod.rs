mod native;

use std::num::NonZero;

use o3::{
    alloc::Global,
    base::num::bounded::Usize,
    buffer::{
        storage::Owned,
        write::{self, Reserved, Sink as _, SpareExt as _, Staged, consume::Error},
    },
};

#[test]
fn rejects_reservation() {
    let mut bytes = b"old".to_vec();
    assert!(Staged::<usize>::try_reserve(&mut bytes, usize::MAX).is_err());
    assert!(matches!(
        Staged::<usize>::try_grow(&mut bytes, usize::MAX),
        Err(o3::alloc::Error::Overflow)
    ));
    assert!(matches!(
        write::Blocks::<{ usize::MAX / 4 + 1 }>::try_new(b"abcd", &mut bytes),
        Err(o3::alloc::Error::Overflow)
    ));
    assert_eq!(bytes, b"old");
}

#[test]
fn stages_blocks() {
    let mut bytes = b"p".to_vec();
    let input = b"abc";
    let mut blocks = write::Blocks::<2>::try_new(input, &mut bytes).expect("block suffix");
    for (used, &expected) in input.iter().enumerate() {
        let (byte, block) = blocks.take().expect("input byte");
        assert_eq!(byte, expected);
        let count = Usize::ZERO.try_add(used).expect("bounded output");
        block.write([byte, b'!'], count);
    }
    assert!(blocks.take().is_none());
    let staged = blocks.into_staged();
    assert_eq!(staged.capacity(), 6);
    assert_eq!(staged.commit(), b"bc!");
    assert_eq!(bytes, b"pbc!");
}

#[test]
fn stages_reserved_suffix() {
    for exact in [true, false] {
        let mut bytes = Global.try_vec(8).expect("reserved backing");
        bytes.extend_from_slice(b"old");
        let pointer = bytes.as_ptr();
        for attempt in 0..3 {
            assert_eq!(bytes, b"old");
            let reserved = if exact {
                Reserved::try_exact(&mut bytes, 5).expect("exact suffix")
            } else {
                Reserved::from(&mut bytes)
            };
            if attempt == 0 {
                continue;
            }
            let mut staged = reserved.into_staged();
            if attempt == 1 {
                staged.write_slice(b"lost").expect("unpublished bytes");
                continue;
            }
            assert_eq!(staged.capacity(), 5);
            assert_eq!(staged.write_slice(b"beyond"), Error::check(6, 5));
            assert_eq!(staged.len(), 0);
            staged.write_slice(b"next!").expect("complete suffix");
            assert_eq!(
                staged.try_complete().expect("exact completion").commit(),
                b"next!"
            );
        }
        assert_eq!(bytes.as_ptr(), pointer);
        assert_eq!(bytes, b"oldnext!");
    }
}

#[test]
fn stages_available_suffix() {
    let mut bytes = b"full".to_vec();
    assert!(Reserved::try_exact(&mut bytes, usize::MAX).is_err());
    let empty = Reserved::from(&mut bytes).into_staged();
    let suffix = empty.try_complete().expect("full").commit();
    assert!(suffix.is_empty());
    assert_eq!(bytes, b"full");
}

#[test]
fn grows_exactly() {
    let mut bytes = b"old".to_vec();
    let mut staged = Staged::<u32>::try_grow(&mut bytes, 2).expect("exact suffix");
    staged.write_slice(b"xy").expect("admitted bytes");
    staged.commit();
    assert_eq!(bytes, b"oldxy");
    assert_eq!(bytes.capacity(), 5);
}

#[test]
fn retains_backing() {
    let mut bytes = Global.try_vec(16).expect("reserved backing");
    bytes.extend_from_slice(b"prefix");
    let pointer = bytes.as_ptr();
    let capacity = bytes.capacity();
    let mut staged = Reserved::try_new(&mut bytes, 5u32)
        .expect("suffix")
        .into_staged();
    assert_eq!((staged.len(), staged.capacity()), (0, 5));
    staged.write_byte(b'a').expect("first");
    let mut spare = staged.spare();
    spare.write_slice(b"b").expect("child");
    write::Commit::commit(spare);
    staged.write_slices([b"c", b"", b"de"]).expect("remaining");
    assert_eq!(staged.len(), 5);
    assert_eq!(staged.write_slice(b"f"), Error::check(1, 0));
    let suffix = staged.commit();
    assert_eq!(suffix, b"abcde");
    assert_eq!(suffix.as_ptr(), pointer.wrapping_add(6));
    suffix[0] = b'A';
    assert_eq!(bytes, b"prefixAbcde");
    assert_eq!(bytes.as_ptr(), pointer);
    assert_eq!(bytes.capacity(), capacity);
}

#[test]
fn retains_capacity() {
    let mut bytes = Global.try_vec(7).expect("reserved backing");
    bytes.extend_from_slice(b"abc");
    assert_eq!(
        Reserved::try_new(&mut bytes, 5u32).err(),
        Error::check(5, 4).err()
    );
    assert_eq!(bytes, b"abc");
    let mut staged = Reserved::<u32>::try_new(&mut bytes, 3)
        .expect("logical limit")
        .into_staged();
    staged.write_slice(b"d").expect("first byte");
    assert_eq!(staged.write_slices([b"x", b"yz"]), Error::check(2, 1));
    assert_eq!(staged.len(), 1);
    staged.write_slice(b"ef").expect("remaining bytes");
    staged.commit();
    assert_eq!(bytes, b"abcdef");
}

#[test]
fn empty_stage() {
    let mut bytes = Vec::new();
    let pointer = bytes.as_ptr();
    let mut staged = Reserved::<u32>::try_new(&mut bytes, 0)
        .expect("empty stage")
        .into_staged();
    staged.write_slice(b"").expect("empty write");
    staged.write_slices([]).expect("empty batch");
    staged
        .write_slices([b"".as_slice(); 3])
        .expect("empty fragments");
    staged.spare().try_complete().expect("empty suffix");
    let suffix = staged.try_complete().expect("empty stage").commit();
    assert!(suffix.is_empty());
    assert_eq!(suffix.as_ptr(), pointer);
    assert!(bytes.is_empty());
    assert_eq!(bytes.capacity(), 0);
    assert_eq!(
        Reserved::try_new(&mut bytes, u32::MAX).err(),
        Error::check(u32::MAX as usize, 0).err()
    );
}

#[test]
fn unpublished_stages() {
    let mut bytes = Global.try_vec(8).expect("reserved backing");
    bytes.extend_from_slice(b"old");
    {
        let mut staged = Reserved::<u32>::try_new(&mut bytes, 5)
            .expect("reserved suffix")
            .into_staged();
        staged.write_slice(b"lost").expect("staged bytes");
    }
    assert_eq!(bytes, b"old");
    let mut staged = Reserved::<u32>::try_new(&mut bytes, 5)
        .expect("reused suffix")
        .into_staged();
    staged.write_slice(b"new").expect("replacement bytes");
    assert_eq!(staged.commit(), b"new");
    assert_eq!(bytes, b"oldnew");
}

#[test]
fn discards_spare() {
    let mut bytes = Global.try_vec(8).expect("reserved backing");
    let mut staged = Reserved::<u32>::try_new(&mut bytes, 8)
        .expect("reserved suffix")
        .into_staged();
    staged.write_slice(b"ab").expect("first fragment");
    {
        let mut spare = staged.spare();
        spare.write_slice(b"lost").expect("discarded fragment");
    }
    assert_eq!(staged.len(), 2);
    let mut spare = staged.spare();
    spare.write_slice(b"gap").expect("incomplete suffix");
    assert_eq!(spare.try_complete(), Error::check(6, 3));
    assert_eq!(staged.len(), 2);
    let mut spare = staged.spare();
    spare.fill(b'x');
    spare.try_complete().expect("full suffix");
    staged.commit();
    assert_eq!(bytes, b"abxxxxxx");
}

#[test]
fn stages_native_extent() {
    let mut bytes = Global.try_vec(8).expect("reserved backing");
    bytes.extend_from_slice(b"old");
    assert_eq!(
        Reserved::try_new(&mut bytes, usize::MAX).err(),
        Error::check(usize::MAX, 5).err()
    );
    let mut staged = Reserved::<usize>::try_new(&mut bytes, 5)
        .expect("native suffix")
        .into_staged();
    staged.write_slice(b"new").expect("native write");
    assert_eq!(staged.commit(), b"new");
    assert_eq!(bytes, b"oldnew");
}

#[test]
fn rejects_short_stage() {
    let mut bytes = b"old".to_vec();
    let mut staged = Staged::<usize>::try_reserve(&mut bytes, 3).expect("suffix");
    staged.write_slice(b"ab").expect("partial suffix");
    assert_eq!(staged.try_complete().err(), Error::check(3, 2).err());
    assert_eq!(bytes, b"old");
    let mut staged = Staged::<usize>::try_reserve(&mut bytes, 3).expect("suffix");
    staged.write_byte(b'a').expect("first byte");
    assert_eq!(staged.write_slice(b"bcd"), Error::check(3, 2));
    staged.write_slice(b"").expect("empty write");
    staged.write_slice(b"bc").expect("remaining suffix");
    staged.try_complete().expect("complete emission").commit();
    assert_eq!(bytes, b"oldabc");
}

#[test]
fn edits_appended_suffix() {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(b"prefix");
    let pointer = bytes.as_ptr();
    Global.try_grow(&mut bytes, 8).expect("reserved suffix");
    let mut append = write::Append::new(&mut bytes);
    append.write_slice(b"tail").expect("suffix");
    assert_eq!(append.as_ref().as_ptr(), pointer.wrapping_add(6));
    assert_eq!(append.as_ref(), b"tail");
    let tail = append.into_mut();
    tail.copy_from_slice(b"TAIL");
    let mut nested = write::Append::new(&mut bytes);
    nested.write_slice(b"discard").expect("nested suffix");
    nested.as_mut().fill(0);
    nested.rollback();
    assert_eq!(bytes, b"prefixTAIL");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn rollback_after_growth() {
    let mut bytes = b"header".to_vec();
    let capacity = bytes.capacity();
    let mut payload = write::Append::new(&mut bytes);
    payload.write_byte(0x55).expect("padding");
    assert_eq!(payload.as_ref().len(), 1);
    payload.rollback();
    assert_eq!(bytes, b"header");
    assert!(bytes.capacity() >= 2 * capacity);
}

#[test]
fn rejects_short_commit() {
    let mut owner = Owned::try_with(4).expect("owner");
    for bytes in [b"ab".as_slice(), b"abcd"] {
        assert!(owner.is_empty());
        let mut writer = owner.spare();
        assert_eq!(writer.write(bytes), bytes.len());
        assert_eq!(writer.try_complete(), Error::check(4, bytes.len() as u32));
    }
    assert_eq!(owner.as_ref(), b"abcd");
    Owned::<()>::default()
        .spare()
        .try_complete()
        .expect("empty");
}

#[test]
fn publishes_bounded_batch() {
    use o3::base::{Zero, num::bounded};

    let mut bytes = vec![0; 8];
    let pointer = bytes.as_ptr();
    let capacity = bytes.capacity();
    {
        let mut batch = write::raw::Batch::new(&mut bytes, bounded::raw::U32::clamp(usize::MAX));
        assert_eq!(batch.reserve(u16::MAX), capacity.min(u16::MAX.into()));
        let mut out = batch.spare();
        out.write_byte(b'x').expect("prefix");
        write::Commit::commit(out);
        assert_eq!(batch.try_publish(), Ok(NonZero::<u16>::MIN));
        assert_eq!(batch.try_publish(), Err(Zero));
    }
    assert_eq!(bytes, b"x");
    let mut batch = write::raw::Batch::new(&mut bytes, bounded::raw::U32::exact::<5>());
    for (width, data) in [(4, b"lost".as_slice()), (3, b"abc"), (2, b"de")] {
        assert_eq!(batch.reserve(width.max(3)), usize::from(width));
        for &byte in data {
            let mut out = batch.spare();
            out.write_byte(byte).expect("fragment");
            write::Commit::commit(out);
        }
        if data != b"lost" {
            assert_eq!(batch.try_publish().expect("nonempty").get(), width);
        }
    }
    assert_eq!(batch.reserve(1), 0);
    let done = batch.finish().into_inner();
    assert_eq!(done, b"abcde");
    assert_eq!((done.as_ptr(), done.capacity()), (pointer, capacity));
}
