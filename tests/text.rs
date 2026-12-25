use o3::{
    data::bytes::text,
    proof::{Primal as _, outcome},
};

pub mod common;

/// six bits after the other as letters, and what fills the last four
fn letters(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits = bytes
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |at| byte >> at & 1));
    let mut text = String::new();
    for six in bits.collect::<Vec<_>>().chunks(6) {
        let place = six.iter().fold(0, |place, bit| place << 1 | bit) << (6 - six.len());
        text.push(LETTERS[usize::from(place)].into());
    }
    text + &"=="[(bytes.len() + 2) % 3..]
}

/// what is spelled is read again, and nothing else is
#[test]
fn base64() {
    use o3::data::bytes::text::Base64;
    use std::array::from_fn;
    assert_eq!(
        (Base64::spell(b"o3"), letters(b"foobar")),
        (*b"bzM=", "Zm9vYmFy".into())
    );
    let all: [u8; 256] = from_fn(|at| (at * 167) as u8);
    for bytes in (0..=all.len()).map(|len| &all[..len]) {
        use o3::data::bytes::write::Scribe as _;
        let (want, mut said, mut room) = (letters(bytes), String::new(), [0; 256]);
        let Ok(()) = said.put((Base64::<true>(bytes), Base64::<false>(bytes)));
        assert_eq!(said, [&want, want.trim_end_matches('=')].concat());
        let back = Base64::decode(want.as_bytes(), &mut room);
        assert!(back.is_ok_and(|back| back == bytes));
    }
    let read = |text: &[u8]| Base64::decode(text, &mut [0; 24]).map(|bytes| letters(bytes));
    for text in common::Texts::new("A|Q|g|=|-|Zm9v|\u{e9}", 5).0 {
        match read(text.as_bytes()) {
            Ok(back) => assert_eq!(back, text),
            Err(outcome::Diverge::Above(_)) => panic!("room enough"),
            Err(outcome::Diverge::Lesser(at)) => {
                let (good, bad) = text.as_bytes().split_at(at);
                let four = &bad[..bad.len().min(4)];
                let is_last = !four.contains(&b'=') || bad.len() == 4;
                assert!(
                    at % 4 == 0 && read(good).is_ok() && !good.contains(&b'='),
                    "{text}"
                );
                assert!(read(four).is_err() || !is_last, "{text}");
            }
        }
    }
    let short = Base64::decode(b"Zm9vYmFy", &mut [0; 4]).err();
    assert!(
        matches!(short, Some(outcome::Diverge::Above(short)) if (short.need, short.spare) == (3, 1))
    );
}

/// `%` and two digits as their byte, `+` as a space, and where neither is
#[test]
fn percent() {
    use o3::data::bytes::text::Percent;
    const FORM: u128 = !(1 << b'%' | 1 << b'+' | 1 << b'&');
    for text in common::Texts::new("%|4|f|4G|+|&|\u{e9}", 5).0 {
        let text = text.as_bytes();
        let hex = |at: usize| char::from(*text.get(at)?).to_digit(16);
        let (mut want, mut at) = (b"<".to_vec(), 0);
        let wrong = loop {
            let Some(byte) = text.get(at) else {
                break None;
            };
            want.push(match (byte, hex(at + 1).zip(hex(at + 2))) {
                (b'%', None) => break Some(at),
                (b'%', Some((high, low))) => {
                    at += 2;
                    (high << 4 | low) as u8
                }
                (b'+', _) => b' ',
                _ => *byte,
            });
            at += 1;
        };
        let mut out = b"<".to_vec();
        let done = Percent::decode::<FORM>(text, &mut out);
        assert_eq!(done, wrong.map_or(Ok(()), |at| Err(outcome::Errant(at))));
        assert_eq!(out, if wrong.is_none() { want } else { b"<".to_vec() });
        let mut rest = text;
        let byte = Percent::take(&mut rest).ok();
        let two = hex(0)
            .zip(hex(1))
            .map(|(high, low)| (high << 4 | low) as u8);
        assert_eq!((byte, rest), (two, &text[2 * two.iter().len()..]));
    }
    let mut path = Vec::new();
    assert!(Percent::decode::<{ !(1 << b'%') }>(b"a+%2B", &mut path).is_ok() && path == b"a++");
}

/// a text without a zero, whole or cut at each `/`
#[test]
fn clean() {
    use o3::data::bytes::scan::ALL;
    const NAME: u128 = ALL & !(1 << b'/' | 1);
    for mut name in common::Texts::new("\x01|/|\0|\u{e9}", 6).0 {
        let copy = name.clone();
        let all = copy.as_bytes();
        let ends = |from: usize, ends: &[u8]| {
            let end = all[from..].iter().position(|byte| ends.contains(byte));
            end.map(|end| (from + end, all[from + end]))
        };
        let want = ends(0, b"/\0").map(|(at, byte)| match byte {
            0 => outcome::Diverge::Lesser(at),
            _ => outcome::Diverge::Above(at),
        });
        assert_eq!(text::Clean::apart(all, b'/').err(), want);
        match text::Clean::take(&mut name) {
            Ok(own) => {
                assert!(name.is_empty() && ends(0, b"\0").is_none());
                assert_eq!(own.view().bytes(), all);
                assert_eq!(text::Clean::from(own.view().part()).bytes(), all);
            }
            Err(at) => assert!(name == copy && ends(0, b"\0") == Some((at, 0))),
        }
        let (mut next, mut start) = (Some(text::Clean::scan::<NAME>(all)), 0);
        while let Some(fields) = next.take() {
            use o3::data::bytes::text::Split;
            match (fields.step(), ends(start, b"/\0")) {
                (Split::More(b'/', rest), Some((end, b'/'))) => {
                    let (head, at) = rest.head();
                    assert_eq!((head.bytes(), at), (&all[start..end], start));
                    (next, start) = (Some(rest), end + 1);
                }
                (Split::Nul(at), Some((end, 0))) => assert_eq!(at, end),
                (Split::Last(whole, at), None) => assert_eq!((whole.bytes(), at), (all, start)),
                _ => panic!("{copy:?}"),
            }
        }
    }
}

/// a name of 255 bytes at the most, and its size where it has one
#[test]
fn affix() {
    use o3::data::bytes::text::Affix;
    let long = [b'x'; 256];
    let short = |len| text::Clean::read(&long[..len]).expect("clean").short();
    for len in 0..=255 {
        use std::num::NonZeroU8;
        let name = short(len).expect("a name");
        assert_eq!(
            (name.bytes(), name.width()),
            (&long[..len], NonZeroU8::new(len as u8))
        );
    }
    assert!(short(256).is_err_and(|short| (short.need, short.spare) == (256, 255)));
    let word = b"tmp".map(|byte| {
        use o3::data::bytes::scan::{ALPHA, Class};
        Class::<ALPHA, true>::parse(byte).expect("a letter")
    });
    assert_eq!(Affix::from(&word).bytes(), b"tmp");
}

/// texts put together for a constant, or in a place of so many bytes
#[test]
fn placed() {
    use o3::{
        data::bytes::text::{Front, Joined, Size, Str},
        proof::outcome::Unequal,
        store::vector::{Borne, Copied},
    };
    use std::fmt::Write as _;
    const SQL: Result<Str<[u8; 10]>, Size> = {
        let mut joined = Joined::BLANK;
        match joined.push(&["SELECT ", "", "한"]) {
            Ok(()) => joined.finish(),
            Err(size) => Err(size),
        }
    };
    assert_eq!(SQL.expect("ten bytes").literal(), "SELECT 한");
    let mut long = Joined::<2>::BLANK;
    assert!(long.push(&["ab", "c"]).is_ok() && long.push(&["de"]).is_ok());
    let (target, source) = (2, 5);
    assert_eq!(
        long.finish().err(),
        Some(Size::Mismatch(Unequal { target, source }))
    );

    let mut row = Str::<Borne<u8, u8, 5, Copied>>::prefix("a한글");
    assert!(row.write_str("7").is_ok() && row.write_str("8").is_err());
    assert_eq!(AsRef::<str>::as_ref(&row), "a한7");
    assert_eq!(Str::join(&Str::hex(0x2f)), "2f");
    assert_eq!(Str::table(b"0a-").map(Str::join), Ok("0a-"));
    assert_eq!(Str::table(b"a\xff").err(), Some(outcome::Errant(0xff)));
    let (front, _) = Front::split(b"abc", 2).expect("two bytes");
    let first = front.pop().map(|(byte, rest)| {
        (
            byte,
            rest.bytes(),
            rest.pop().is_some_and(|(_, rest)| rest.pop().is_none()),
        )
    });
    assert_eq!(first, Some((b'a', &b"b"[..], true)));
}

/// texts and what stands beside them come out as std sorts them
fn same(list: &[(&str, usize)]) {
    use o3::data::bytes::text::Sorted;
    let (mut rows, mut want) = (Sorted::with_capacity(list.len()), list.to_vec());
    for (text, value) in list {
        rows.push(text, *value);
    }
    want.sort();
    let mut rows = rows.into_iter();
    for (at, row) in want.into_iter().enumerate() {
        let left = list.len() - at;
        assert_eq!(
            (rows.size_hint(), rows.next()),
            ((left, Some(left)), Some(row)),
            "{list:?}"
        );
    }
    assert_eq!(
        (rows.next(), rows.size_hint()),
        (None, (0, Some(0))),
        "{list:?}"
    );
}

#[test]
fn sorted() {
    use common::Dice;
    let near = common::Texts::new("\0|a|\u{80}|0123456789abcdef", 3).0;
    for (one, two) in near
        .iter()
        .flat_map(|one| near.iter().map(move |two| (one, two)))
    {
        same(&[(one, 1), (two, 0)]);
    }
    let mut dice = Dice::default();
    for round in 0..2_000 {
        let count = dice.below([4, 40, 400][round % 3]);
        let mut list: Vec<_> = (0..count)
            .map(|at| (near[dice.below(near.len())].as_str(), at))
            .collect();
        let mut rest = list.as_mut_slice();
        while round % 2 == 0 && !rest.is_empty() {
            let (run, tail) = rest.split_at_mut(1 + dice.below(rest.len()));
            run.sort();
            if dice.below(4) == 0 {
                run.reverse();
            }
            rest = tail;
        }
        same(&list);
    }
}
