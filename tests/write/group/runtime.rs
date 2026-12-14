use std::{array, cell::Cell, mem::MaybeUninit};

use crate::common::buffer::scatter::{Placed, Source};

use o3::buffer::{
    pool,
    storage::{Owned, inline},
    write::{self, Fill, Init as _, Sink, SpareExt as _, consume::Error},
};

#[test]
fn appends_vector_batches() {
    let mut out = Vec::with_capacity(12);
    out.extend_from_slice(b"prefi");
    out.write_byte(b'x').expect("prefix");
    let pointer = out.as_ptr();
    out.write_slices([]).expect("empty");
    out.write_slices([b"xy", b"", b"xy"]).expect("repeated");
    assert_eq!(out.as_ptr(), pointer);
    assert_eq!(out, b"prefixxyxy");
    out.write_slices([b"1234", b"5678"]).expect("growth");
    assert_eq!(out, b"prefixxyxy12345678");
}

#[test]
fn rejects_pair_atomically() {
    fn check(mut out: impl Sink<Error = Error> + AsRef<[u8]>, need: usize, room: usize) {
        assert_eq!(
            out.write_slices([b"abcd", b"efg"]),
            Error::check(need, room)
        );
        assert!(out.as_ref().is_empty());
        out.write_slices([b"one", b"two"]).expect("exact retry");
        assert_eq!(out.as_ref(), b"onetwo");
    }

    check(inline::Bytes::<6>::new(), 3, 2);
    let pool = pool::Pool::try_new(1, 6).expect("pool");
    check(pool.cursor().expect("free slot"), 7, 6);
}

#[test]
fn slice_groups() {
    let input: [u8; 136] = array::from_fn(|i| i as u8);
    let src = 1 + (input.as_ptr().addr() & 1);
    let mut bytes = [0xa5; 136];
    let dst = 3 + (bytes.as_ptr().addr() & 1);
    let calls = Cell::new(Some(0));
    for len in (0..=17).chain([128]) {
        let data = &input[src..src + 2 + len];
        let (head, tail) = data.split_at(2);
        for room in 0..=data.len() {
            let (need, prior) = if room < head.len() {
                (head.len(), 0)
            } else {
                (tail.len(), head.len())
            };
            let status = Error::check(need, room - prior);
            for partial in [false, true] {
                bytes.fill(0xa5);
                let mut expected = bytes;
                let mut out = write::raw::Slice::new(&mut bytes[dst - 1..dst + room]);
                out.write_byte(b'p').expect("prefix");
                let result = if partial {
                    out.write_pair(head, tail)
                } else {
                    out.write_slices([head, tail])
                };
                assert_eq!(result, status);
                let used = if room == data.len() {
                    room
                } else if partial {
                    prior
                } else {
                    0
                };
                expected[dst - 1] = b'p';
                expected[dst..dst + used].copy_from_slice(&data[..used]);
                assert_eq!(out.into_mut(), &expected[dst - 1..dst + used]);
                assert_eq!(bytes, expected);
            }
        }

        bytes.fill(0xa5);
        let mut out = write::raw::Slice::new(&mut bytes[dst..dst + data.len()]);
        out.write_slices([]).expect("empty group");
        out.try_init(Placed {
            body: Source(head, &calls),
            tail,
            slack: 0,
        })
        .expect("admitted cursor");
        assert_eq!(out.into_mut(), data);
    }
}

#[test]
fn replaces_inline_suffix() {
    let mut bytes = inline::Bytes::<8>::from_slice(b"original").expect("source bytes");
    assert_eq!(bytes.try_replace(2, 5, [b"ab", b"cd"]), Error::check(2, 1));
    assert_eq!(bytes.as_ref(), b"original");
    bytes.try_replace(2, 5, [b"x", b"yz"]).expect("exact");
    assert_eq!(bytes.as_ref(), b"orxyz");
    let backing = *bytes.backing_mut();
    assert_eq!(
        bytes.try_replace(2, 7, [b"ab", b"cd", b"ef"]),
        Error::check(2, 1)
    );
    assert_eq!(bytes.len(), 5);
    assert_eq!(*bytes.backing_mut(), backing);
    bytes
        .try_replace(usize::MAX, usize::MAX, [b"end"])
        .expect("clamped");
    assert_eq!(bytes.as_ref(), b"orxyzend");
}

#[test]
fn inline_preserves_suffix() {
    let mut wide = inline::Bytes::<260, u16>::new();
    wide.backing_mut().fill(0xa5);
    wide.write_slice(&[b'a'; 255]).expect("prefix");
    assert_eq!(wide.write_slices([b"abc", b"def"]), Error::check(3, 2));
    assert_eq!(wide.len(), 255);
    assert_eq!(&wide.backing_mut()[255..], &[0xa5; 5]);

    wide.write_slices([]).expect("an empty batch fits");
    assert_eq!(wide.len(), 255);
    wide.write_slices([b"ab", b"", b"cde"]).expect("exact");
    assert_eq!(wide.len(), 260);
    assert_eq!(&wide.as_ref()[..255], &[b'a'; 255]);
    assert_eq!(&wide.as_ref()[255..], b"abcde");

    wide.truncate(255);
    wide.as_mut().fill(b'z');
    assert_eq!(wide.as_ref(), &[b'z'; 255]);
    assert_eq!(&wide.backing_mut()[255..], b"abcde");
}

#[test]
fn keeps_rejected_sources() {
    let mut bytes = [0xa5; 8];
    let mut writer = write::raw::Slice::new(&mut bytes);
    writer.write_byte(b'a').expect("first");
    writer.write_slice(b"bc").expect("prefix");
    writer.write_slices([]).expect("empty");
    assert_eq!(writer.write_slices([b"defg", b"hi"]), Error::check(2, 1));
    let written = writer.into_mut();
    assert_eq!(written, b"abc");
    written[0] = b'A';
    assert_eq!(&bytes, b"Abc\xa5\xa5\xa5\xa5\xa5");
    let mut writer = write::raw::Slice::new(&mut bytes[3..]);
    writer.write_slices([b"de", b"fgh"]).expect("exact");
    assert_eq!(writer.write_byte(b'c'), Error::check(1, 0));
    writer.write_slices([b""]).expect("empty fragment");
    assert_eq!(writer.len(), 5);
    assert_eq!(&bytes, b"Abcdefgh");
}

#[test]
fn wipes_spare() {
    for (prefix, expected) in [(b"ab".as_slice(), *b"<ab\0\0\0>"), (b"abcde", *b"<abcde>")] {
        let mut bytes = *b"<!!!!!>";
        let mut writer = write::raw::Slice::new(&mut bytes[1..6]);
        writer.write_slice(prefix).expect("prefix fits");
        writer.reborrow().wipe_spare();
        assert_eq!(writer.len(), prefix.len());
        assert_eq!(bytes, expected);
    }

    let mut encoded = [0xa5; 48];
    write::Output::wipe(&mut encoded);
    assert_eq!(encoded, [0; 48]);
    write::Output::wipe(&mut []);
}

#[test]
fn checks_slice_completion() {
    for (room, data) in [(4, b"ab".as_slice()), (4, b"abcd"), (0, b"")] {
        let mut bytes = [0; 4];
        let mut out = write::raw::Slice::new(&mut bytes[..room]);
        out.write_slice(data).expect("prefix");
        assert_eq!(out.try_complete(), Error::check(room, data.len()));
    }
}

#[test]
fn lent_progress() {
    let mut first = [MaybeUninit::uninit(); 8];
    first[0].write(b'p');
    let mut written = 1usize;
    let mut second = [MaybeUninit::uninit(); 8];
    {
        // SAFETY: this owner retains its initialized one-byte prefix.
        let mut first = unsafe { write::raw::Slice::from_parts(&mut first, &mut written) };
        let mut second = write::raw::Slice::uninit(&mut second);
        {
            let mut stage = first.stage();
            let mut loan = stage.body();
            loan.write_slice(b"a").expect("prefix");
            assert_eq!(loan.write_slices([b"1234", b"567"]), Error::check(3, 2));
            assert_eq!(loan.len(), 1);
            loan = second.reborrow();
            loan.write_slice(b"bc").expect("other parent");
            stage.commit();
        }
        assert_eq!(first.into_mut(), b"pa");
        assert_eq!(second.into_mut(), b"bc");
    }
    assert_eq!(written, 2);
}

#[test]
fn stages_room() {
    let mut bytes = [MaybeUninit::uninit(); 10];
    let mut parent = write::raw::Slice::uninit(&mut bytes);
    parent.write_byte(b'p').expect("prefix");
    assert_eq!(
        parent.try_stage(usize::MAX).err(),
        Error::check(usize::MAX, 9).err()
    );
    {
        let mut stage = parent.try_stage(8).expect("partition");
        let mut framing = stage.body();
        framing.write_slice(b"old").expect("frame");
        let mut body = framing.stage();
        body.body().write_slice(b"body").expect("body");
        assert_eq!(body.body().into_mut(), b"body");
        body.commit();
    }
    assert_eq!(parent.len(), 1);
    let mut stage = parent.try_stage(9).expect("longer frame");
    stage.body().write_slice(b"extended").expect("body");
    stage.commit();
    assert_eq!(parent.into_mut(), b"pextended");
}

#[test]
fn backfills_staged_head() {
    for room in 0usize..=3 {
        for prior in 0..=room {
            let staged = &b"abc"[..prior];
            let spare = room - prior;
            for width in 0..=spare + 1 {
                for len in 0..=spare.saturating_sub(width) {
                    let mut bytes = [MaybeUninit::uninit(); 6];
                    let mut parent = write::raw::Slice::uninit(&mut bytes[1..]);
                    let prefix = &b"p"[..room % 2];
                    parent.write_slice(prefix).expect("parent prefix");
                    let mut target = parent.reborrow();
                    let mut stage = target.try_stage(room).expect("bounded suffix");
                    stage.body().write_slice(staged).expect("staged prefix");
                    let mut frame = match stage.try_split(width) {
                        Ok(frame) => frame,
                        Err(error) => {
                            assert_eq!(Err(error), Error::check(width, spare));
                            assert_eq!(parent.as_ref(), prefix);
                            parent.write_byte(b'!').expect("reuse after refusal");
                            continue;
                        }
                    };
                    let body = &b"123"[..len];
                    assert_eq!(frame.body().remaining(), spare - width);
                    frame.body().write_slice(body).expect("bounded payload");
                    assert_eq!(frame.body().as_ref(), body);
                    let head = &b"XYZ"[..width];
                    assert_eq!(frame.head().remaining(), width);
                    frame.head().write_slice(head).expect("backfill");
                    frame.try_commit().expect("complete head");
                    assert_eq!(parent.as_ref(), [prefix, staged, head, body].concat());
                }
            }
        }
    }

    let mut bytes = *b"<.....!>";
    let mut parent = write::raw::Slice::new(&mut bytes[1..]);
    parent.write_byte(b'p').expect("prefix");
    for attempt in 0..3 {
        let mut stage = parent.try_stage(4).expect("retry");
        stage.body().write_byte(b'a').expect("prior head");
        let mut frame = stage.try_split(2).expect("header");
        frame.body().write_byte(b'd').expect("payload");
        let mut short = frame.head().try_limit(1, 0).expect("short loan");
        short.write_byte(b'b').expect("partial head");
        short.try_complete().expect("local extent");
        if attempt == 2 {
            frame.head().write_byte(b'c').expect("resume");
            frame.try_commit().expect("full head");
            break;
        }
        if attempt == 1 {
            assert_eq!(frame.try_commit(), Error::check(3, 2));
        }
        assert_eq!(parent.as_ref(), b"p");
    }
    assert_eq!(parent.into_mut(), b"pabcd");
    assert_eq!(&bytes, b"<pabcd!>");
}

#[test]
fn compacts_spare_split() {
    use o3::buffer::write::raw::Pad as _;

    for (head, body, expected) in [
        (b"XY".as_slice(), b"1234".as_slice(), b"PabXY1234!zz"),
        (b"XYZ", b"1234", b"PabXYZ1234zz"),
        (b"XY", b"", b"PabXY!!!!!zz"),
    ] {
        let mut owner = Owned::try_with(12).expect("owner");
        owner.write_byte(b'P').expect("prefix");
        let Ok(mut out) = owner.spare().try_tail::<2>(9) else {
            panic!("tail")
        };
        out.write_byte(b'a').expect("outer");
        let mut writer = out.slice();
        let mut stage = writer.stage();
        stage.body().write_byte(b'b').expect("prior");
        let mut split = stage.try_split(3).expect("head");
        split.body().write_slice(body).expect("body");
        split.head().write_slice(head).expect("header");
        write::raw::Stage::compact(split);
        let room = out.remaining();
        assert_eq!(out.try_pad(0, room + 1), Error::check(room + 1, room));
        out.slice().try_pad(b'!', room).expect("exact");
        write::Commit::commit(out.tail(b"zz"));
        assert_eq!(owner.as_ref(), expected);
    }
}

#[test]
fn keeps_usize_length() {
    assert!(
        matches!(Error::check(usize::MAX, usize::MAX - 1), Err(error)
        if { let (expected, actual) = error.into_parts(); (expected.get(), actual) == (usize::MAX, usize::MAX - 1) })
    );
}

#[test]
fn writes_fitting_prefix() {
    let mut owner = Owned::try_with(3).expect("owner");
    let mut writer = owner.spare();
    assert_eq!(writer.write(b"abcdef"), 3);
    assert_eq!(writer.write(b"x"), 0);
    assert_eq!(writer.write(b""), 0);
    assert_eq!(writer.as_mut_slice(), b"abc");
    write::Commit::commit(writer);
    assert_eq!(owner.as_ref(), b"abc");
}

#[test]
fn drains_original_tail() {
    let mut owner = Owned::try_with(5).expect("owner");
    let bytes = b"abcdef";
    let (mut first, mut source) = bytes.split_at(1);
    let mut writer = owner.spare();
    assert_eq!(writer.write(b"p"), 1);
    assert_eq!(writer.drain(&mut first), Fill::Partial);
    assert!(first.is_empty());
    assert_eq!(owner.as_ref(), b"pa");
    assert_eq!(owner.spare().drain(&mut source), Fill::Full);
    assert_eq!(owner.as_ref(), b"pabcd");
    assert_eq!(source, b"ef");
    assert_eq!(source.as_ptr(), bytes[4..].as_ptr());
    assert_eq!(owner.spare().drain(&mut source), Fill::Full);
    assert_eq!(source, b"ef");
    assert_eq!(owner.as_ref(), b"pabcd");
    let mut empty = Owned::<()>::default();
    assert_eq!(empty.spare().drain(&mut source), Fill::Full);
    assert_eq!(source, b"ef");
    assert!(empty.is_empty());
}

#[test]
fn spare_room() {
    let mut owner = write::raw::Grant::try_new(Vec::with_capacity(8), 4).expect("grant");
    let mut prefix = owner.spare();
    prefix.write_byte(b'p').expect("prefix");
    write::Commit::commit(prefix);
    let mut spare = owner.spare();
    for (room, tail, need, left) in [(2, b"bc".as_slice(), 2, 1), (usize::MAX, b"bcd", 3, 2)] {
        assert_eq!(
            spare.limit(room).write_slices([b"a", tail]),
            Error::check(need, left)
        );
        assert_eq!(spare.len(), 0);
    }
    spare
        .limit(3)
        .write_slices([b"a", b"bc"])
        .expect("exact fit");
    assert_eq!(spare.len(), 3);
    write::Commit::commit(spare);
    assert_eq!(owner.as_ref(), b"pabc");
}
