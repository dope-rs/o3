use o3::data::bytes::scan;

pub mod common;

/// goes from one stop to the first one `N` behind it
fn skips<const N: usize>(mut stops: scan::Stops, mut marks: u64) {
    while let Some(stop) = stops.first() {
        let at = marks.trailing_zeros();
        assert_eq!(stop.get(), at as usize);
        marks &= u64::MAX.unbounded_shl(at + N as u32);
        stops = stop.skip::<N>();
    }
    assert_eq!(marks, 0);
}

/// each look at a text says of its bytes what `parse` says of one
fn looks<const SET: u128, const STRICT: bool>(text: &[u8]) {
    use o3::proof::range::Slice;
    let is_out = |byte: &u8| scan::Class::<SET, STRICT>::parse(*byte).is_err();
    let marks = |from: usize| {
        let rest = text.get(from..).unwrap_or_default().iter().take(64);
        let all = rest
            .enumerate()
            .map(|(at, byte)| u64::from(is_out(byte)) << at);
        all.sum::<u64>()
    };
    let len = text.len();
    let stop = text.iter().position(is_out).unwrap_or(len);
    assert_eq!(scan::Class::<SET, STRICT>::cut(text), text.split_at(stop));
    for from in [0, 1, len / 2, len, len + 1] {
        let real = scan::Class::<SET, STRICT>::marks(text, from);
        assert_eq!(real, marks(from), "{from} of {len}");
    }
    if let Ok(few) = Slice::try_new(text) {
        assert_eq!(scan::Class::<SET, STRICT>::few(few), marks(0), "{len}");
    }
    if let Some(block) = text.first_chunk() {
        assert_eq!(scan::Class::<SET, STRICT>::block(block), marks(0));
    }
    for (at, word) in text.as_chunks().0.iter().enumerate() {
        let stops = scan::Class::<SET, STRICT>::stops(word);
        skips::<1>(stops, marks(16 * at) & 0xffff);
        skips::<2>(stops, marks(16 * at) & 0xffff);
        skips::<15>(stops, marks(16 * at) & 0xffff);
    }
}

fn both<const SET: u128>(text: &[u8]) {
    looks::<SET, false>(text);
    looks::<SET, true>(text);
    let (plain, rest) = scan::Ascii::<SET>::cut(text);
    let plain = plain.as_str();
    assert_eq!(
        scan::Class::<SET, true>::cut(text),
        (plain.as_bytes(), rest)
    );
    let word = scan::Ascii::<SET>::parse(text).map(|word| word.as_str());
    assert_eq!(
        word,
        rest.first()
            .map_or(Ok(plain), |byte| Err((plain.len(), *byte)))
    );
}

/// one set for each way in which a scanner of ours looks for the letters of a set
fn sets(text: &[u8]) {
    both::<0>(text);
    both::<{ scan::ALL }>(text);
    both::<{ scan::CLEAN }>(text);
    both::<{ scan::HOST }>(text);
    both::<{ scan::PRINT }>(text);
    both::<{ scan::DIGIT }>(text);
    both::<{ !scan::DIGIT }>(text);
    both::<{ !(1 << b',' | 1 << b':' | 5 << b'[' | 5 << b'{') }>(text);
    both::<{ 1 | 1 << b'&' | 1 << b'<' }>(text);
    both::<{ !(1 | 1 << b'&' | 1 << b'<') }>(text);
    both::<{ !(1 << b'<' | 1 << b'>' | 1 << b'&') }>(text);
    both::<{ u128::MAX / 3 }>(text);
}

/// each byte in each place of a word, and one that stops in each place of a text of each length
#[test]
fn classes() {
    for start in 0..=u8::MAX {
        for len in [usize::from(start) % 67, 64 + usize::from(start) % 20] {
            let text: Vec<u8> = (0..len).map(|at| start.wrapping_add(at as u8)).collect();
            sets(&text);
        }
    }
    for (len, at) in (0..40)
        .chain([64, 65])
        .flat_map(|len| (0..len).map(move |at| (len, at)))
    {
        for stop in [0x80, b'<', b'7'] {
            let mut text = vec![b'r'; len];
            text[at] = stop;
            sets(&text);
        }
    }
}

fn is_in<const SET: u128>(byte: u8) -> bool {
    scan::Class::<SET, true>::parse(byte).is_ok()
}

/// what the sets are
#[test]
fn letters() {
    for byte in 0..=u8::MAX {
        use o3::data::bytes::scan::{ALPHA, UPPER};
        let is_host = byte.is_ascii_alphanumeric() || b"-._".contains(&byte);
        let is_clean = matches!(byte, 0x20..0x80) && !b"\"\\".contains(&byte);
        assert_eq!(is_in::<UPPER>(byte), byte.is_ascii_uppercase());
        assert_eq!(is_in::<ALPHA>(byte), byte.is_ascii_alphabetic());
        assert_eq!(is_in::<{ scan::DIGIT }>(byte), byte.is_ascii_digit());
        assert_eq!(is_in::<{ scan::ALNUM }>(byte), byte.is_ascii_alphanumeric());
        assert_eq!(is_in::<{ scan::HOST }>(byte), is_host);
        assert_eq!(is_in::<{ scan::PRINT }>(byte), matches!(byte, 0x20..0x7f));
        assert_eq!(is_in::<{ scan::CLEAN }>(byte), is_clean);
        assert_eq!(is_in::<{ scan::ALL }>(byte), byte.is_ascii());
    }
    let row = b"Ab-".map(|byte| scan::Class::<{ scan::HOST }, true>::parse(byte).expect("host"));
    assert_eq!(scan::Ascii::from(row.as_slice()).as_str(), "Ab-");
    let row = row.map(scan::Class::lower);
    assert_eq!(scan::Ascii::from(row.as_slice()).as_str(), "ab-");
    let whole = scan::Class::<{ scan::HOST }, false>::split("a\u{e9}?");
    assert_eq!(whole, ("a\u{e9}", "?"));
}

/// whether a word stays in a set, and whether what ends it is the byte asked for, from some place on
fn fence<const SET: u128, const END: u8>(word: &[u8; 16]) {
    let fence = scan::Class::<SET, true>::fence::<END>(word);
    let first = word.iter().position(|byte| !is_in::<SET>(*byte));
    let is_shut = |from| first.is_some_and(|at| word[at] == END && at >= from);
    let shut = [
        fence.is_shut::<0>(),
        fence.is_shut::<1>(),
        fence.is_shut::<15>(),
    ];
    assert_eq!(
        (fence.is_open(), shut),
        (first.is_none(), [0, 1, 15].map(is_shut))
    );
}

/// a name that a colon ends, by a plan of two tables and by a set that has none
#[test]
fn fences() {
    for (end, other) in (0..256).map(|place| (place / 16, place % 16)) {
        for byte in *b"\0\x14-/09:@AZaz~\x7f\x80\xff" {
            let mut word = [b'e'; 16];
            (word[end], word[other]) = (b':', byte);
            fence::<{ scan::ALNUM | 1 << b'-' }, b':'>(&word);
            fence::<{ scan::HOST }, b':'>(&word);
            word[end] = b'"';
            fence::<{ scan::CLEAN }, b'"'>(&word);
            let mut word = [20; 16];
            (word[end], word[other]) = (b':', byte);
            fence::<{ 1 << 3 | 1 << 20 | 1 << 37 | 1 << 54 | 1 << 71 }, b':'>(&word);
        }
    }
}

/// what is looked up ahead is what a look at the place itself says, wherever one goes
fn walk<const SET: u128>(mut ahead: scan::Ahead<SET>, mut is_wide: bool, dice: &mut common::Dice) {
    let text = ahead.as_bytes();
    let whole = str::from_utf8(text);
    let mut from = dice.below(text.len().min(130) + 1);
    for turn in 0..24 {
        let marks = |base| match is_wide {
            true => scan::Class::<SET, false>::marks(text, base),
            false => scan::Class::<SET, true>::marks(text, base),
        };
        let base = from - from % 64;
        let here = marks(base) & u64::MAX << (from % 64);
        let run = text.get(from..).map(|rest| match is_wide {
            true => scan::Class::<SET, false>::cut(rest).0,
            false => scan::Class::<SET, true>::cut(rest).0,
        });
        let want = run.and_then(|run| str::from_utf8(run).ok());
        if dice.below(2) == 0 {
            assert_eq!(ahead.cut(from), want, "{from} of {text:?}");
        }
        assert_eq!(ahead.marks(from), [here, marks(base + 64)]);
        assert_eq!(ahead.cut(from), want, "{from} of {text:?}");
        for block in 2..dice.below(5) {
            assert_eq!(ahead.advance(), marks(base + 64 * block));
        }
        from = match dice.below(8) {
            0 => dice.below(text.len() + 70),
            1 => from.saturating_sub(dice.below(100)),
            _ => from + run.map_or(0, <[u8]>::len) + 1,
        };
        if turn == 12 {
            assert_eq!(ahead.widen(), whole.map(drop));
            is_wide = whole.is_ok();
        }
    }
    let beyond = (ahead.cut(usize::MAX), ahead.marks(usize::MAX));
    assert_eq!(beyond, (None, [0; 2]));
    ahead.advance();
}

#[test]
fn ahead() {
    let mut dice = common::Dice::default();
    for _ in 0..2_000 {
        let (size, rare) = (dice.below(420), [3, 12, 80, 500][dice.below(4)]);
        let mut text = String::new();
        while text.len() < size {
            text.push_str(match dice.below(rare) {
                0 => ["\"", "\\", "\n", "\0", " ", "\x7f"][dice.below(6)],
                1 => ["\u{e9}", "\u{c54c}", "\u{1f980}"][dice.below(3)],
                _ => "a",
            });
        }
        let mut text = text.into_bytes();
        if let Some(byte) = text.get_mut(dice.below(5 * size + 1)) {
            *byte = dice.word() as u8;
        }
        walk::<{ scan::CLEAN }>(scan::Ahead::new(&text), false, &mut dice);
        walk::<{ scan::ALL }>(scan::Ahead::new(&text), false, &mut dice);
        if let Ok(whole) = str::from_utf8(&text) {
            walk::<{ scan::CLEAN }>(scan::Ahead::from(whole), true, &mut dice);
        }
    }
}

/// the first byte that is one of two, or this one, among those that lie next to it
#[test]
fn finds() {
    const NEAR: [u8; 4] = [b'/', b'?', b'.', 0xaf];
    for text in 0..4usize.pow(9) {
        use o3::data::bytes::scan::Hit;
        let text: Vec<u8> = (0..9).map(|at| NEAR[text >> (2 * at) & 3]).collect();
        let text = &text[usize::from(text[0] == b'.')..];
        let place = |set: &[u8]| text.iter().position(|byte| set.contains(byte));
        let (at, hit) = (place(b"?/"), Hit::find(text, b"?/").ok());
        assert_eq!(hit.map(Hit::sides), at.map(|at| text.split_at(at)));
        assert_eq!(hit.map(Hit::split), at.map(|at| text.split_at(at + 1)));
        let parts = at.map(|at| (&text[..at], text[at], &text[at + 1..]));
        assert_eq!(hit.map(Hit::parts), parts);
        let sides = place(b"/").map(|at| text.split_at(at));
        assert_eq!(Hit::find(text, b"/").ok().map(Hit::sides), sides);
    }
}

/// two digits as a byte, and what two texts have in common
#[test]
fn pairs() {
    use o3::data::bytes::scan::Equal;
    for digits in (0..=u16::MAX).map(u16::to_be_bytes) {
        use o3::data::bytes::scan::Hex;
        let [high, low] = digits.map(|digit| char::from(digit).to_digit(16));
        let want = high.zip(low).map(|(high, low)| (high << 4 | low) as u8);
        assert_eq!(Hex::pair(digits).ok(), want);
        assert_eq!(
            Hex::parse(digits[0]).ok().map(Hex::get),
            high.map(|high| high as u8)
        );
    }
    assert_eq!(Equal::strip(b"Hosts", b"Host"), Some(&b"s"[..]));
    assert_eq!(
        [
            Equal::strip(b"Hos", b"Host"),
            Equal::strip(b"host", b"Host")
        ],
        [None; 2]
    );
    assert!(Equal::matches(b"Host", b"Host") && !Equal::matches(b"Hosts", b"Host"));
}

/// a text at the front of a message, by itself and where it lies, is one where std says so
fn judged(whole: &[u8], size: usize) {
    use o3::data::bytes::text::{Front, Str};
    let bytes = &whole[..size];
    let want = str::from_utf8(bytes);
    assert_eq!(Str::new(bytes).map(Str::text), want, "{bytes:x?}");
    let (front, behind) = Front::split(whole, size).expect("inside");
    assert_eq!((front.bytes(), behind), whole.split_at(size));
    assert_eq!(Str::front(front).map(Str::text), want, "{bytes:x?}");
}

/// the first two bytes of a letter before right and wrong ends, looked at as one letter, first among many and behind others
#[test]
fn utf8() {
    const ENDS: [&[u8]; 9] = [
        b"",
        b"\x80",
        b"\x80a",
        b"\xbfa",
        b"\xc0a",
        b"\xbf\xbf",
        b"\x80\x80a",
        b"\x80\xc0a",
        b"\xc0\x80a",
    ];
    let few = |last: u8| [b'a', 0x80].into_iter().chain(last..=u8::MAX);
    for pair in few(0xbf).flat_map(|first| few(0x7f).map(move |second| [first, second])) {
        for end in ENDS {
            let text = [b"\xc3\xa9\xc3\xa9", &pair[..], end].concat();
            for text in [&text[4..], &text[2..], &text] {
                judged(text, text.len());
            }
        }
    }
}

/// two wrong bytes in the two halves by which a short text is looked at do not hide each other
#[test]
fn halves() {
    for (len, at) in (17..=32).flat_map(|len| (0..16).map(move |at| (len, at))) {
        let mut text = vec![b'a'; len];
        (text[at], text[len - 16 + at]) = (0x80, 0x80);
        judged(&text, len);
    }
}

/// letters of each length, whole and broken, where blocks of the scanner end, before one that is plain and one that is not
#[test]
fn blocks() {
    let letters = "a\u{80}\u{7ff}\u{800}\u{ffff}\u{10000}\u{10ffff}".chars();
    for (letter, before) in letters.flat_map(|letter| (0..140).map(move |before| (letter, before)))
    {
        for tail in [
            "",
            "a",
            "aaaaa\u{e9}",
            &"a".repeat(64),
            &["a".repeat(20), "\u{e9}".into(), "a".repeat(64)].concat(),
        ] {
            for head in ["", "\u{e9}\u{e9}"] {
                let front = format!("{head}{}{letter}", "a".repeat(before));
                let text = [&front, tail].concat().into_bytes();
                judged(&text, text.len());
                judged(&text, front.len());
                judged(&text, front.len() - 1);
                for wrong in [b'a', 0x80, 0xc0, 0xff] {
                    let mut text = text.clone();
                    text[front.len() - 1] = wrong;
                    judged(&text, text.len());
                }
            }
        }
    }
}
