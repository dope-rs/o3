use o3::{data::bytes::scan, proof::Primal as _};

pub mod common;

const EVEN: u128 = u128::MAX / 3;

#[test]
fn classes() {
    for byte in 0..=u8::MAX {
        let host = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_');
        for at in [0, 7, 8, 15, 16, 23, 31, 32, 39, 40, 42] {
            let mut input = [b'q'; 43];
            input[at] = byte;
            let stop = if host { input.len() } else { at };
            let wide = if byte.is_ascii() { stop } else { input.len() };
            assert_eq!(
                scan::Class::<{ scan::HOST }, true>::cut(&input),
                input.split_at(stop)
            );
            assert_eq!(
                scan::Class::<{ scan::HOST }, false>::cut(&input),
                input.split_at(wide)
            );
            let word = scan::Ascii::<{ scan::HOST }>::parse(&input);
            if host {
                assert_eq!(word.expect("host").as_str().as_bytes(), input);
            } else {
                assert_eq!(word, Err((at, byte)));
            }
        }
    }
    assert_eq!(
        scan::Class::<{ scan::HOST }, true>::split("abcé?"),
        ("abc", "é?")
    );
    assert_eq!(
        scan::Class::<{ scan::HOST }, false>::split("abcé?"),
        ("abcé", "?")
    );
}

fn cuts<const SET: u128>(input: &[u8]) {
    let is_set = |byte: u8| byte < 128 && SET >> byte & 1 == 1;
    let end = |strict: bool| {
        let stop = |byte: &u8| !is_set(*byte) && (strict || *byte < 128);
        input.iter().position(stop).unwrap_or(input.len())
    };
    let strict = input.split_at(end(true));
    assert_eq!(scan::Class::<SET, true>::cut(input), strict);
    let (plain, rest) = scan::Ascii::<SET>::cut(input);
    assert_eq!((plain.as_str().as_bytes(), rest), strict);
    let wide = input.split_at(end(false));
    assert_eq!(scan::Class::<SET, false>::cut(input), wide);
}

fn blocks<const SET: u128, const STRICT: bool>(bed: &[u8; 64]) {
    let is_out = |byte: &u8| scan::Class::<SET, STRICT>::parse(*byte).is_err();
    let place = |stops, is_out| stops << 1 | u64::from(is_out);
    let want = bed.iter().rev().map(is_out).fold(0, place);
    assert_eq!(scan::Class::<SET, STRICT>::block(bed), want);
    for len in 0..=64 {
        use o3::proof::range::Slice;
        let few = scan::Class::<SET, STRICT>::few(Slice::prefix(&bed[..len]));
        assert_eq!(few, want & !u64::MAX.unbounded_shl(len as u32), "{len}");
        for from in [0, 1, len / 2, len, len + 1] {
            let marks = scan::Class::<SET, STRICT>::marks(&bed[..len], from);
            assert_eq!(marks, few.unbounded_shr(from as u32), "{from} of {len}");
        }
    }
    for word in bed.as_chunks().0 {
        let stops = scan::Class::<SET, STRICT>::stops(word);
        skips::<1>(stops, word, is_out);
        skips::<2>(stops, word, is_out);
        skips::<15>(stops, word, is_out);
    }
}

fn skips<const N: usize>(mut stops: scan::Stops, word: &[u8; 16], is_out: impl Fn(&u8) -> bool) {
    let mut from = 0;
    while let Some(stop) = stops.first() {
        let at = word[from..].iter().position(&is_out).expect("a stop");
        assert_eq!(stop.get(), from + at);
        from = 16.min(from + at + N);
        stops = stop.skip::<N>();
    }
    assert!(!word[from..].iter().any(is_out));
}

fn both<const SET: u128>(bed: &[u8; 64]) {
    blocks::<SET, false>(bed);
    blocks::<SET, true>(bed);
}

#[test]
fn words() {
    const LOW: u128 = !(u16::MAX as u128 | 1 << 0x1b | 1 << b':');
    const HALF: u128 = !(u64::MAX as u128 | 1 << b'{');
    const ENDS: u128 = !(1 << b',' | 1 << b':' | 1 << b']' | 1 << b'}' | ((1 << 33) - 1));
    const TAGS: u128 = !(1 << b'<' | 1 << b'>' | 1 << b'&');
    const SIGNS: u128 = 1 << b',' | 1 << b':' | (5 << b'[') | (5 << b'{');
    const RUNS: [u128; 3] = [(1 << 20) - 1, u128::MAX << 90, 0xfff << 40];
    for start in 0..=u8::MAX {
        use o3::data::bytes::scan::{DIGIT, UPPER};
        use std::array::from_fn;
        let bed = from_fn(|at| start.wrapping_add(at as u8));
        both::<{ scan::CLEAN }>(&bed);
        both::<ENDS>(&bed);
        both::<LOW>(&bed);
        both::<HALF>(&bed);
        both::<TAGS>(&bed);
        both::<{ scan::ALNUM }>(&bed);
        both::<{ scan::ALNUM | 1 << b'-' }>(&bed);
        both::<{ scan::HOST }>(&bed);
        both::<{ scan::PRINT }>(&bed);
        both::<{ scan::ALL }>(&bed);
        both::<DIGIT>(&bed);
        both::<{ !DIGIT }>(&bed);
        both::<UPPER>(&bed);
        both::<SIGNS>(&bed);
        both::<{ !SIGNS }>(&bed);
        both::<{ RUNS[0] }>(&bed);
        both::<{ !RUNS[0] }>(&bed);
        both::<{ RUNS[1] }>(&bed);
        both::<{ !RUNS[1] }>(&bed);
        both::<{ RUNS[2] }>(&bed);
        both::<{ !RUNS[2] }>(&bed);
        both::<{ 1 << 64 }>(&bed);
        both::<{ !(1 << 64) }>(&bed);
        both::<EVEN>(&bed);
        both::<{ !EVEN }>(&bed);
        both::<0>(&bed);
        both::<{ 1 << 127 }>(&bed);
        both::<{ !1 }>(&bed);
        both::<{ !(1 << 127) }>(&bed);
    }
}

fn fence<const SET: u128, const END: u8>(mut word: [u8; 16], end: usize) {
    word[end] = END;
    let fence = scan::Class::<SET, true>::fence::<END>(&word);
    let is_out = |byte: &u8| scan::Class::<SET, true>::parse(*byte).is_err();
    let first = word.iter().position(is_out);
    let is_shut = |from| first.is_some_and(|at| word[at] == END && at >= from);
    assert_eq!(fence.is_open(), first.is_none());
    assert_eq!(fence.is_shut::<0>(), is_shut(0));
    assert_eq!(fence.is_shut::<1>(), is_shut(1));
    assert_eq!(fence.is_shut::<8>(), is_shut(8));
    assert_eq!(fence.is_shut::<15>(), is_shut(15));
}

#[test]
fn fences() {
    const NAME: u128 = scan::ALNUM | 1 << b'-';
    const STEPS: u128 = 1 << 3 | 1 << 20 | 1 << 37 | 1 << 54 | 1 << 71;
    for (end, other) in (0..256).map(|place| (place / 16, place % 16)) {
        for byte in *b"\0\x14-/09:@AZaz\"\\~\x7f\x80\xff" {
            let mut word = [b'e'; 16];
            word[other] = byte;
            fence::<NAME, b':'>(word, end);
            fence::<{ scan::CLEAN }, b'"'>(word, end);
            word.fill(20);
            word[other] = byte;
            fence::<STEPS, b':'>(word, end);
        }
    }
}

/// a text at the front of a message, by itself and where it lies, as std judges it
fn judged(whole: &[u8], size: usize) {
    use o3::data::bytes::text::{Front, Str};
    let text = &whole[..size];
    let want = str::from_utf8(text);
    assert_eq!(Str::new(text).map(Str::text), want, "{text:x?}");
    let (front, behind) = Front::split(whole, size).expect("inside");
    assert_eq!((front.bytes(), behind), whole.split_at(size));
    assert_eq!(Str::front(front).map(Str::text), want, "{text:x?}");
}

#[test]
fn tails() {
    const FEW: u128 = 1 | 1 << b'&' | 1 << b'<';
    for len in 0..50 {
        for at in 0..len.max(1) {
            for byte in [0, b'&', b'~', 0x80, 0xc3] {
                let mut input = vec![b'q'; len];
                for at in [at, at + 1, at + 5] {
                    if let Some(place) = input.get_mut(at) {
                        *place = byte;
                    }
                }
                cuts::<{ scan::ALL }>(&input);
                cuts::<{ scan::HOST }>(&input);
                cuts::<{ scan::PRINT }>(&input);
                cuts::<FEW>(&input);
                cuts::<{ !FEW }>(&input);
            }
        }
    }
}

#[test]
fn random() {
    let mut dice = common::Dice::default();
    let mut next = || dice.word() >> 32;
    let edges = [0, 31, 32, b'"', b'\\', 126, 127, 128, 255, b'0', b':', b'@'];
    for len in 0..=200 {
        for shift in 0..16 {
            use std::iter::successors;
            let rare = [2, 16, 128, 1024][next() as usize % 4];
            let mut bed: Vec<u8> = successors(Some(b'a'), |_| {
                Some(match next() {
                    n if n % rare != 0 => b'a' + (n >> 16) as u8 % 26,
                    n if n >> 16 & 1 == 0 => edges[(n >> 17) as usize % edges.len()],
                    n => (n >> 17) as u8,
                })
            })
            .take(shift + len + 16)
            .collect();
            let (end, tail) = (shift + len, [b'"', 0xff][len % 2]);
            bed[end..].fill(tail);
            let input = &bed[shift..end];
            cuts::<{ scan::ALL }>(input);
            cuts::<{ scan::HOST }>(input);
            cuts::<{ scan::PRINT ^ 1 << 32 }>(input);
            cuts::<{ scan::CLEAN }>(input);
            cuts::<EVEN>(input);
            cuts::<{ !EVEN }>(input);
            cuts::<0>(input);
            judged(&bed[shift..], len);
        }
    }
}

#[test]
fn stops() {
    const QUOTED: u128 = !(1 << b'"' | 1 << b'\\');
    let mut run = [b'a'; 41];
    run[7] = 0xe3;
    run[9] = b'\n';
    run[26] = b'\\';
    run[40] = b'"';
    assert_eq!(
        scan::Class::<{ scan::CLEAN }, true>::cut(&run),
        run.split_at(7)
    );
    assert_eq!(scan::Class::<QUOTED, true>::cut(&run), run.split_at(7));
    assert_eq!(
        scan::Class::<{ scan::CLEAN }, false>::cut(&run),
        run.split_at(9)
    );
    assert_eq!(scan::Class::<QUOTED, false>::cut(&run), run.split_at(26));
    let input = b"one\r\ntwo";
    let found = const { scan::Hit::find(b"one\r\ntwo", b":\n") };
    let hit = found.expect("separator");
    assert_eq!(hit.sides(), input.split_at(4));
    assert_eq!(hit.split(), input.split_at(5));
    assert_eq!(hit.parts(), (&input[..4], b'\n', &input[5..]));
    assert!(scan::Hit::find(input, b"?").is_err());
}

fn found<const N: usize>(text: &[u8], choices: &[u8; N]) {
    let place = text.iter().position(|byte| choices.contains(byte));
    let hit = scan::Hit::find(text, choices).ok();
    let sides = hit.map(scan::Hit::sides);
    assert_eq!(sides, place.map(|at| text.split_at(at)), "{text:x?}");
}

#[test]
fn finds() {
    let mut dice = common::Dice::default();
    for _ in 0..200_000 {
        const NEAR: [u8; 16] = *b".........\x2e/\xaf0?\0\x01";
        let kinds = 1 + dice.below(NEAR.len());
        let text = (0..dice.below(40)).map(|_| NEAR[dice.below(kinds)]);
        let text = text.collect::<Vec<_>>();
        found(&text, b"/");
        found(&text, b"/?");
        found(&text, &[0]);
        found(&text, &[0x80, b'0', 1]);
    }
}

#[test]
fn rows() {
    use o3::store::vector::{Borne, Copied};
    let host = |byte| scan::Class::<{ scan::HOST }, true>::parse(byte).expect("host");
    let mut name = Borne::<_, u8, 3, Copied>::BLANK;
    for class in b"0a-".map(host) {
        name.vacant().expect("room").insert(class);
    }
    let word = scan::Ascii::from(name.as_ref());
    assert_eq!(word.as_str(), "0a-");
}

fn walks<const SET: u128>(text: &[u8], mut next: impl FnMut() -> usize) {
    use o3::data::bytes::scan::Ahead;
    let mut ahead = Ahead::<SET>::new(text);
    assert_eq!(ahead.as_bytes(), text);
    let whole = str::from_utf8(text);
    let (mut from, mut is_wide) = (0, false);
    for turn in 0..48 {
        let rest = text.get(from..).unwrap_or_default();
        let is_mark = |byte: &u8| match byte {
            0..128 => SET >> byte & 1 == 0,
            _ => !is_wide,
        };
        let to = from + rest.iter().position(is_mark).unwrap_or(rest.len());
        let want = match whole {
            Ok(text) if is_wide => text.get(from..to),
            _ => text.get(from..to).and_then(|run| str::from_utf8(run).ok()),
        };
        assert_eq!(ahead.cut(from), want, "{from} of {text:?}");
        let marks = |from: usize| {
            let block = text.get(from..).unwrap_or_default().iter();
            block
                .take(64 - from % 64)
                .enumerate()
                .fold(0, |marks, (at, byte)| {
                    marks | u64::from(is_mark(byte)) << (from % 64 + at)
                })
        };
        let base = from - from % 64;
        assert_eq!(ahead.marks(from), [marks(from), marks(base + 64)]);
        for block in 2..next() % 5 {
            assert_eq!(ahead.advance(), marks(base + 64 * block), "{from}");
        }
        from = match next() % 8 {
            0 => next() % (text.len() + 70),
            1 => from.saturating_sub(next() % 100),
            _ => from + want.unwrap_or_default().len() + 1,
        };
        if turn % 16 == 15 {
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
    let mut next = || (dice.word() >> 32) as usize;
    for turn in 0..4_000 {
        let (size, rare) = (next() % 420, [3, 12, 80, 500][next() % 4]);
        let mut text = Vec::new();
        while text.len() < size {
            match next() % rare {
                0 => text.push([b'"', b'\\', b'\n', 0, b' ', 127][next() % 6]),
                1 => text.extend_from_slice(["é", "알", "🦀"][next() % 3].as_bytes()),
                _ => text.push(b'a' + (next() % 26) as u8),
            }
        }
        if turn % 5 == 0 && !text.is_empty() {
            let at = next() % text.len();
            text[at] = next() as u8;
        }
        use o3::data::bytes::scan::ALPHA;
        walks::<{ scan::CLEAN }>(&text, &mut next);
        walks::<ALPHA>(&text, &mut next);
        walks::<{ scan::ALL }>(&text, &mut next);
    }
}

#[test]
fn dense() {
    let letters = [
        "\u{80}",
        "é",
        "\u{7ff}",
        "\u{800}",
        "알",
        "\u{ffff}",
        "\u{10000}",
        "🦀",
        "\u{10ffff}",
    ];
    for first in letters {
        for second in letters {
            for tail in [
                "",
                "a",
                "a much longer plain tail of more than sixteen bytes, and then é",
            ] {
                let text = format!("{first}{second}{first}{tail}");
                for from in 0..=text.len() {
                    for end in from..=text.len() {
                        judged(&text.as_bytes()[from..], end - from);
                    }
                }
            }
        }
    }
}

#[test]
fn equal() {
    use o3::data::bytes::scan::Equal;
    const { assert!(Equal::matches(b"Host", b"Host")) }
    assert!(!Equal::matches(b"Host", b"host") && !Equal::matches(b"Host", b"Hosts"));
    assert_eq!(Equal::strip(b"Hosts", b"Host"), Some(&b"s"[..]));
    assert!(Equal::strip(b"Hos", b"Host").is_none());
}

#[test]
fn letters() {
    let mut dice = common::Dice::default();
    let mut next = || dice.word() >> 32;
    for turn in 0..300_000 {
        let mut text = vec![b'a'; next() as usize % 24];
        for _ in 0..1 + next() % 5 {
            use std::iter::repeat_with;
            let code = [0x800, 0x1_0000, 0x11_0000][next() as usize % 3];
            let mut buf = [0; 4];
            if let Some(char) = char::from_u32((next() % code) as u32) {
                text.extend(char.encode_utf8(&mut buf).bytes());
            }
            text.extend(repeat_with(|| b'0' + (next() % 10) as u8).take(turn % 7));
        }
        if turn % 2 == 0 && !text.is_empty() {
            let at = next() as usize % text.len();
            text[at] = next() as u8;
        }
        judged(&text, text.len());
    }
}

#[test]
fn utf8() {
    let same = |text: &[u8]| judged(text, text.len());
    let edges = [
        0u8, 0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1,
        0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xff,
    ];
    for a in edges {
        for b in edges {
            for c in edges {
                for d in edges {
                    for from in [0, 14, 61, 62] {
                        let mut text = [b'x'; 70];
                        text[from..from + 4].copy_from_slice(&[a, b, c, d]);
                        same(&text);
                    }
                    same(&[a, b, c, d]);
                }
                same(&[a, b, c]);
            }
        }
    }
    let text = "a\u{e9}\u{20ac}\u{1f680}\u{10ffff}\u{800}\u{ffff} plain and longer ".repeat(9);
    for end in 0..text.len() {
        same(&text.as_bytes()[..end]);
        same(&text.as_bytes()[end..]);
        for bad in [0x80, 0xc3, 0xff] {
            let mut text = text.clone().into_bytes();
            text[end] = bad;
            same(&text);
        }
    }
}
