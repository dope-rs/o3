use o3::{
    data::bytes::{
        self,
        write::{self, Phrase as _, Scribe as _, swap},
    },
    proof::{decimal, outcome, width},
};

pub mod common;

#[test]
fn window() {
    let mut window = [b'.'; 14];
    let mut spill = write::Spill::new(&mut window);
    spill.run(b"abc");
    spill.run((decimal::Printer::new(12u8), "xyz"));
    assert!(!spill.is_heap());
    assert_eq!((spill.count(), spill.spare()), (8, 6));
    assert_eq!(spill.live(), b"abc12xyz");
    spill.run(b"123456");
    assert_eq!(spill.spare(), 0);
    spill.truncate(5);
    spill.run(b"");
    assert_eq!(spill.finish(), Ok(5));
    assert_eq!(&window, b"abc12xyz123456");
}

#[test]
fn heap() {
    let mut window = [b'.'; 4];
    let mut spill = write::Spill::new(&mut window);
    spill.run(b"abcd");
    spill.run(decimal::Printer::new(-7i64));
    assert!(spill.is_heap());
    for n in 0..1000u32 {
        spill.run((",", decimal::Printer::new(n)));
    }
    let want = (0..1000).fold("abcd-7".to_owned(), |text, n| format!("{text},{n}"));
    assert_eq!(spill.live(), want.as_bytes());
    assert_eq!(spill.finish(), Err(want.into_bytes()));
    assert_eq!(&window, b"abcd");
}

#[test]
fn fit() {
    let mut window = [b'.'; 24];
    let mut spill = write::Spill::new(&mut window);
    assert_eq!(spill.fit(&(b"id=", decimal::Printer::new(7u32))), Ok(()));
    let long = [b'x'; 20];
    let short = outcome::Dearth {
        need: 21,
        spare: 20,
    };
    assert_eq!(spill.fit(&(&long[..], b"!")), Err(short));
    assert!(!spill.is_heap());
    assert_eq!(spill.live(), b"id=7");
    assert_eq!(spill.fit(&&long[..]), Ok(()));
    assert_eq!(spill.finish(), Ok(24));
    assert_eq!(&window, b"id=7xxxxxxxxxxxxxxxxxxxx");
}

#[test]
fn bits() {
    use common::Dice;
    let mut dice = Dice::default();
    for (most, spare) in [
        (0, 0),
        (1, 1),
        (5, 7),
        (7, 7),
        (8, 15),
        (63, 63),
        (100, 127),
    ] {
        for size in 0..=2 * spare + 9 {
            for room in [0, spare + 7, spare + 10, 4 * spare + 64] {
                let mut window = vec![b'.'; room];
                let mut text = write::Spill::new(&mut window);
                text.run(b"ab");
                let mut bits = text.bits(most);
                let (mut want, mut left, mut run) = (vec![], 8 * size as u32, 0);
                while left != 0 {
                    let width = left.min(1 + dice.below(24) as u32);
                    if run + width > 56 {
                        bits.flush();
                        run = 0;
                    }
                    let code = dice.word() % (1 << width);
                    bits.put(code, width);
                    want.extend((0..width).map(|at| code >> at & 1));
                    (left, run) = (left - width, run + width);
                }
                let bytes = want.chunks(8).map(|eight| {
                    let bits = eight.iter().rev();
                    bits.fold(0, |byte, bit| byte << 1 | *bit as u8)
                });
                let is_here = size <= spare;
                let short = outcome::Dearth { need: size, spare };
                assert_eq!(bits.finish(), if is_here { Ok(()) } else { Err(short) });
                let mut want = b"ab".to_vec();
                want.extend(bytes.filter(|_| is_here));
                assert_eq!(text.live(), want, "{most} {size} {room}");
                assert_eq!(text.is_heap(), room < spare + 10);
                text.run(b"!");
                assert_eq!(text.live().last(), Some(&b'!'));
            }
        }
    }
}

#[test]
fn room() {
    let mut window = [b'.'; 8];
    let mut text = write::Spill::new(&mut window);
    text.run(b"ab");
    assert_eq!(text.room(0), b"");
    text.room(2).copy_from_slice(b"cd");
    assert_eq!(text.room(4), b"....");
    assert!(!text.is_heap());
    text.truncate(5);
    assert_eq!(text.room(4), [0; 4]);
    assert!(text.is_heap());
    assert_eq!(text.live(), b"abcd.\0\0\0\0");
    text.truncate(6);
    text.run(b"xyz");
    text.truncate(7);
    assert_eq!(text.room(3), [0; 3]);
    assert_eq!(text.finish(), Err(b"abcd.\0x\0\0\0".to_vec()));
}

#[test]
fn halves() {
    let mut text = write::Spill::new(&mut []);
    let mut bits = text.bits(2);
    bits.put(1, 1);
    bits.flush();
    bits.put(0b1_0000_0011, 9);
    assert_eq!(bits.finish(), Ok(()));
    let _ = text.bits(100);
    assert_eq!(text.live(), [0b0000_0111, 0b10]);
}

const TAGS: u128 = !(1 << b'&' | 1 << b'<');

struct Words;

impl swap::Words<TAGS> for Words {
    const LIST: &'static [(u8, &'static str)] = &[(b'&', "&amp;"), (b'<', "&lt;")];
}

/// `early`: how many bytes before the end of its room a phrase may be told to be too long
fn fits(phrase: impl write::Phrase + Copy, early: usize) {
    let mut want = Vec::new();
    let Ok(()) = want.put(phrase);
    for room in 0..=want.len() + 80 {
        let mut window = [b'.'; 300];
        let mut spill = write::Spill::new(&mut window[..room]);
        match spill.fit(&phrase) {
            Ok(()) => assert!(!spill.is_heap() && room >= want.len()),
            Err(short) => {
                assert!(short.need > short.spare && spill.count() == 0 && !spill.is_heap());
                assert!(room < want.len() + early, "{room}");
                spill.run(phrase);
            }
        }
        assert_eq!(Vec::from(spill), want, "{room}");
        fills(phrase, &want, &mut window[..room]);
        assert!(window[room..].iter().all(|byte| *byte == b'.'));
        let mut text = Vec::with_capacity(room);
        let Ok(()) = text.put(phrase);
        let Ok(()) = text.put((phrase, "."));
        assert_eq!(text, [&want[..], &want, b"."].concat(), "{room}");
    }
}

fn fills(phrase: impl write::Phrase, want: &[u8], window: &mut [u8]) {
    use o3::data::bytes::write::Window;
    let (need, spare) = (want.len(), window.len());
    let mut text = Window::new(window);
    let done = text.put(phrase);
    let count = text.count();
    if need <= spare {
        assert_eq!((done, &window[..count]), (Ok(()), want));
    } else {
        assert_eq!(done, Err(outcome::Dearth { need, spare }));
        assert_eq!(count, 0);
    }
}

#[test]
fn inside() {
    let texts = [
        "",
        "a",
        "\n",
        "a & <b>",
        "\u{1}\u{2}\u{3}",
        "more than sixteen, \\ and & \"more\"",
        "<<<<<<<<<<<<<<<<<<<<",
    ];
    for (one, other) in texts.iter().flat_map(|one| texts.map(|other| (one, other))) {
        use o3::data::bytes::write::swap::Text;
        let text = Text::<Words, TAGS>::new(other);
        let is_clean = [one, other]
            .iter()
            .all(|text| quoted(text).len() == text.len() + 2);
        let early = if is_clean { 0 } else { 7 };
        let [one, other] = [one, other].map(write::Quote);
        fits(("{", (one, (",", (other, "}")))), early);
        fits((one, (text, (other, "}"))), 7);
        fits((text, (one, (text, other))), 7);
    }
}

#[test]
fn values() {
    use o3::data::bytes::write::Lead;
    static HEAD: write::Fixed<32> = write::Fixed::new(b"content-length: ");
    static LEAD: Lead<32> = Lead {
        text: HEAD,
        own: Some(8),
    };
    let real = |value| decimal::Real::double(value).expect("finite");
    for (few, many) in [(0u16, 0), (7, -7), (999, 1_000_000), (65_535, i64::MIN)] {
        use o3::data::Decimal;
        let price = Decimal::<i64, 8>(many);
        let part = write::Prefix::new(b"a row of a sheet, longer than sixteen", few.into());
        let (few, many) = (decimal::Printer::new(few), decimal::Printer::new(many));
        fits((&few, (&many, (price, "\r\n"))), 80);
        fits((&HEAD, (&few, (true, (false, (&many, part))))), 80);
        fits((&LEAD, (part, (Some(price), ":"))), 80);
    }
    for value in [0.0, -0.0, 0.1, -12.5e300, 5e-324, 103.988463, 1e16] {
        fits((real(value), (",", (real(-value), "]"))), 97);
    }
}

#[test]
fn owned() {
    let mut spill = write::Spill::from(Vec::with_capacity(3));
    spill.run(b"abc");
    drop(spill);
    let mut spill = write::Spill::new(&mut []);
    assert_eq!(spill.count(), 0);
    spill.run(b"a");
    assert_eq!(Vec::from(spill), b"a");
    assert_eq!(Vec::from(write::Spill::new(&mut [1, 2])), b"");
}

fn quoted(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' | '\\' => {
                out.push('\\');
                out.push(letter);
            }
            '\n' => out.push_str("\\n"),
            '\0'..='\x1f' => write!(out, "\\u{:04x}", letter as u32).expect("a string"),
            _ => out.push(letter),
        }
    }
    out.push('"');
    out
}

#[test]
fn inner() {
    for input in [
        "",
        "a",
        "clean and longer than sixteen",
        "a\"b",
        "\n",
        "tail\\",
        "\u{e9}\0\u{e9}",
    ] {
        for room in [0, 8, 80] {
            let mut window = [b'.'; 80];
            let said = write::Text(input);
            let mut spill = write::Spill::new(&mut window[..room]);
            spill.run(("<", (said, (said, ">"))));
            let bare = quoted(input);
            let bare = &bare[1..bare.len() - 1];
            assert_eq!(Vec::from(spill), format!("<{bare}{bare}>").as_bytes());
            let mut line = String::new();
            line.put(said).expect("string");
            assert_eq!(line, bare);
        }
    }
}

/// what is written of the text at the front of a message, as a string of JSON and as it stands
fn told(whole: &[u8], size: usize, room: usize) -> (Vec<u8>, bool) {
    let (front, _) = bytes::text::Front::split(whole, size).expect("inside");
    let mut jury = write::Jury::new();
    let mut window = [b'.'; 200];
    let mut spill = write::Spill::new(&mut window[..room]);
    let lent = write::Unread::new(front, &jury);
    spill.run((("<", write::Text(lent)), ((">", lent), "|")));
    let told = Vec::from(spill);
    assert!(window[room..].iter().all(|byte| *byte == b'.'));
    (told, jury.is_sure())
}

#[test]
fn unread() {
    let clean = "abcdefghijklmnopqrstuvwxyz 0123456789ABCDEFGHIJ";
    let marks = [
        "",
        "\"",
        "\\\n",
        "\u{7f}",
        "\u{e9}",
        "\u{1f980}\"",
        "é한\u{1}",
    ];
    let tails = [
        "",
        "\0\0\0\u{5}",
        "\"\u{e9} and what others wrote behind it",
    ];
    for (len, at) in (0..=clean.len()).flat_map(|len| (0..=len).map(move |at| (len, at))) {
        for (mark, tail) in marks.iter().flat_map(|mark| tails.map(|tail| (mark, tail))) {
            let text = [&clean[..at], mark, &clean[at..len]].concat();
            let (size, whole) = (text.len(), [&text, tail].concat());
            let bare = quoted(&text);
            let want = format!("<{}>{text}|", &bare[1..bare.len() - 1]);
            for room in [0, want.len(), want.len() + 16, 200] {
                let told = told(whole.as_bytes(), size, room);
                assert_eq!(told, (want.clone().into_bytes(), true));
            }
            for wrong in [0xff, 0xc3, 0xa9].iter().filter(|_| at < size) {
                use std::str::from_utf8;
                let mut bytes = whole.clone().into_bytes();
                bytes[at] = *wrong;
                let right = from_utf8(&bytes[..size]).map_err(|error| error.valid_up_to());
                let text = right.or_else(|count| from_utf8(&bytes[..count]));
                let text = text.expect("as far as it is one");
                let bare = quoted(text);
                let want = format!("<{}>{text}|", &bare[1..bare.len() - 1]);
                for room in [0, want.len(), 200] {
                    let want = (want.clone().into_bytes(), right.is_ok());
                    assert_eq!(told(&bytes, size, room), want);
                }
            }
        }
    }
    assert_eq!(told("é".as_bytes(), 1, 200), (b"<>|".to_vec(), false));
}

#[test]
fn lent() {
    let jury = write::Jury::new();
    for text in [
        "",
        "a",
        "é",
        "a \"b\" & more than sixteen",
        "\n\n\n\n\n\n\n\n",
    ] {
        let whole = [text, " and behind it the next message"].concat();
        let size = text.len();
        let (front, _) = bytes::text::Front::split(whole.as_bytes(), size).expect("inside");
        let lent = write::Unread::new(front, &jury);
        fits((write::Text(lent), (lent, write::Text(lent))), 23);
        fits(("[", (write::Quote(text), (write::Text(lent), "]"))), 23);
    }
}

#[test]
fn quote() {
    let clean = "abcdefghijklmnopqrstuvwxyz\u{e9} 0123456789ABCDEFGHIJ";
    for len in (0..=clean.len()).filter(|len| clean.is_char_boundary(*len)) {
        let clean = &clean[..len];
        for room in [0, len + 1, len + 2, 80] {
            let mut window = [b'.'; 80];
            let mut spill = write::Spill::new(&mut window[..room]);
            spill.run(write::Quote(clean));
            assert_eq!(spill.is_heap(), room < len + 2);
            assert_eq!(Vec::from(spill), quoted(clean).as_bytes());
            assert!(window[room.min(len + 2)..].iter().all(|byte| *byte == b'.'));
        }
        for at in (0..len).filter(|at| clean.is_char_boundary(*at)) {
            for letter in ["\"", "\\", "\0", "\x1f", "\n\n"] {
                let input = [&clean[..at], letter, &clean[at..]].concat();
                for room in [0, len + 4, 160] {
                    let mut window = [b'.'; 160];
                    let mut spill = write::Spill::new(&mut window[..room]);
                    spill.run(write::Quote(&input));
                    assert_eq!(Vec::from(spill), quoted(&input).as_bytes(), "{len} {at}");
                    assert!(window[room..].iter().all(|byte| *byte == b'.'));
                }
            }
        }
    }
}

#[test]
fn fixed() {
    const ALL: &[u8; 64] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ+/";
    const NONE: write::Fixed<16> = write::Fixed::BLANK;
    const HALF: write::Fixed<16> = write::Fixed::new(b"0123").and(b"").and(b"4567");
    const FULL: write::Fixed<16> = write::Fixed::new(b"0123456789abcdef");
    const MORE: write::Fixed<48> = write::Fixed::new(b"0123456789abcdef").and(b"ghijklmnopqrstuvw");
    const LAST: write::Fixed<64> = write::Fixed::new(ALL);
    fn check<const N: usize>(part: &'static write::Fixed<N>) {
        let len = part.as_bytes().len();
        assert_eq!(part.as_bytes(), &ALL[..len]);
        let most = len.next_multiple_of(16);
        for room in [0, len, most, 2 * most + 3, 160] {
            let mut window = [b'.'; 160];
            let mut spill = write::Spill::new(&mut window[..room]);
            spill.run((part, (part, "|")));
            let want = [&ALL[..len], &ALL[..len], b"|"].concat();
            assert_eq!(spill.live(), want);
            drop(spill);
            assert!(window[room..].iter().all(|byte| *byte == b'.'));
        }
        let mut count = Vec::new();
        count.put(part).expect("memory");
        assert_eq!(count, &ALL[..len]);
        for part in 0..=len + 1 {
            let mut spill = write::Spill::new(&mut []);
            spill.run(MORE.prefix(part));
            assert_eq!(spill.live(), &ALL[..part.min(MORE.len())]);
        }
    }
    check(&NONE);
    check(&HALF);
    check(&FULL);
    check(&MORE);
    check(&LAST);
}

#[test]
fn whole() {
    const NAME: write::Fixed<16> = write::Fixed::new(b"{\"name\":");
    const SIZE: write::Fixed<16> = write::Fixed::new(b",\"size\":");
    const FLAG: write::Fixed<16> = write::Fixed::new(b",\"flag\":");
    const MORE: write::Fixed<16> = write::Fixed::new(b",\"more\":");
    for name in [
        "",
        "a",
        "short",
        "a text of more than sixteen bytes",
        "a \"quote\"",
        "\n",
    ] {
        for more in [
            "",
            "\\",
            "nothing to escape here",
            "\u{1}\u{2}\u{3}\u{4}\u{5}",
        ] {
            for flag in [false, true] {
                let count = decimal::Printer::new(-7_000_000i64);
                let tail = (&FLAG, (flag, (&MORE, (write::Quote(more), "}"))));
                let text = (&NAME, (write::Quote(name), ((&SIZE, &count), tail)));
                let want = format!(
                    "{{\"name\":{},\"size\":-7000000,\"flag\":{flag},\"more\":{}}}",
                    quoted(name),
                    quoted(more)
                );
                let mut exact = Vec::new();
                let Ok(()) = exact.put(text);
                assert_eq!((exact.len(), exact), (text.size(), want.clone().into()));
                for room in 0..128 {
                    let mut window = [b'.'; 128];
                    let mut spill = write::Spill::new(&mut window[..room]);
                    spill.run(text);
                    assert_eq!(Vec::from(spill), want.as_bytes());
                    assert!(window[room..].iter().all(|byte| *byte == b'.'));
                }
            }
        }
    }
}

fn number<T: width::Bitwidth + Copy + ToString>(value: T) {
    let mut window = [b'.'; 48];
    let mut spill = write::Spill::new(&mut window);
    spill.run((
        ("<", decimal::Printer::new(value)),
        (">", decimal::Printer::new(value)),
    ));
    let want = format!("<{0}>{0}", value.to_string());
    assert_eq!(spill.live(), want.as_bytes());
    let limit = decimal::Printer::<T>::LIMIT;
    let slack = if limit > 9 {
        21usize.saturating_sub(limit)
    } else {
        2
    };
    assert_eq!(spill.is_heap(), 2 * limit + 2 + slack > 48);
    let mut window = [b'.'; 48];
    let (room, guard) = window.split_at_mut(limit + slack);
    let mut spill = write::Spill::new(room);
    assert_eq!(spill.fit(&decimal::Printer::new(value)), Ok(()));
    assert_eq!(spill.live(), value.to_string().as_bytes());
    assert!(guard.iter().all(|byte| *byte == b'.'));
}

#[test]
fn numbers() {
    use std::iter::successors;
    let powers = successors(Some(1u64), |n| n.checked_mul(10));
    let edges = powers.flat_map(|n| [n - 1, n, n + 1, n.wrapping_mul(9)]);
    let shifts = (0..64).flat_map(|shift| [1u64 << shift, (1 << shift) - 1]);
    for n in edges.chain(shifts).chain(0..20_000).chain([u64::MAX]) {
        number(n);
        number(n as i64);
        number(-(n as i64 >> 1));
        number(n as u32);
        number(n as i32);
        number(n as u16);
        number(n as i16);
        number(n as u8);
        number(n as i8);
        number(u128::from(n) << 60);
    }
    number(i64::MIN);
    number(i128::MIN);
    number(u128::MAX);
}

#[test]
fn flags() {
    let mut window = [b'.'; 32];
    let mut spill = write::Spill::new(&mut window);
    spill.run((true, (",", (false, ","))));
    spill.run(true);
    assert_eq!(spill.live(), b"true,false,true");
    assert_eq!(Vec::from(spill), b"true,false,true");
}

#[test]
fn reals() {
    let check = |value: f64, want: &str| {
        let real = decimal::Real::double(value).expect("finite");
        let mut window = [b'.'; 64];
        let mut spill = write::Spill::new(&mut window);
        spill.run(("<", (real, ">")));
        let line = str::from_utf8(spill.live()).expect("text").to_owned();
        assert_eq!(line, format!("<{want}>"));
        let mut line = String::new();
        line.put(real).expect("string");
        assert_eq!(line, want);
        assert_eq!(want.parse(), Ok(value));
    };
    for (value, want) in [
        (0.0, "0"),
        (-0.0, "-0.0"),
        (5.0, "5"),
        (-1200.0, "-1200"),
        (0.05, "0.05"),
        (-103.988463, "-103.988463"),
        (12.75, "12.75"),
        (0.000012345678901234568, "0.000012345678901234568"),
        (1.5e-7, "1.5e-7"),
        (1e-7, "1e-7"),
        (0.1 + 0.2, "0.30000000000000004"),
        (1234567890123.4567, "1234567890123.4568"),
        (9007199254740992.0, "9007199254740992"),
        (12345678901234567.0, "12345678901234568"),
        (1e16, "10000000000000000"),
        (1e17, "1e17"),
        (1.7976931348623157e308, "1.7976931348623157e308"),
        (5e-324, "5e-324"),
        (-2.2250738585072014e-308, "-2.2250738585072014e-308"),
    ] {
        check(value, want);
    }
    for mass in (0..1u32 << 24).step_by(839) {
        let value = f64::from(mass) / 1e4;
        let mut spill = write::Spill::new(&mut []);
        spill.run(decimal::Real::double(value).expect("finite"));
        let line = str::from_utf8(spill.live()).expect("text");
        assert_eq!(line.parse(), Ok(value), "{line}");
    }
}

#[test]
fn prefix() {
    let source: Vec<u8> = (0..80).collect();
    for from in 0..80 {
        for len in 0..=81 - from {
            let mut window = [b'.'; 100];
            let mut spill = write::Spill::new(&mut window);
            spill.run(("<", (write::Prefix::new(&source[from..], len), ">")));
            let end = (from + len).min(80);
            let want = [b"<", &source[from..end], b">"].concat();
            assert_eq!(Vec::from(spill), want);
        }
    }
}

#[test]
fn block() {
    let source = b"0123456789abcdefghijklmnopqrstuv";
    for (one, two) in (0..=32).flat_map(|one| (0..=32).map(move |two| (one, two))) {
        let part = |len| {
            use o3::{data::bytes::write::Block, proof::range::Fitted};
            Block(source, Fitted::try_from(len).expect("within"))
        };
        let want = [&source[..one], b",", &source[..two], b";"].concat();
        let text = ([part(one)], (",", ([part(two)], ";")));
        for room in [0, one, one + two, 63, 64, 65, 66, 67, 90] {
            let mut window = [b'.'; 90];
            let mut spill = write::Spill::new(&mut window[..room]);
            assert_eq!(spill.fit(&text).is_ok(), room >= 66);
            if spill.count() == 0 {
                spill.run(text);
            }
            assert_eq!(Vec::from(spill), want);
            assert!(window[room..].iter().all(|byte| *byte == b'.'));
        }
        let mut exact = Vec::new();
        let Ok(()) = exact.put(text);
        assert_eq!((exact.len(), exact), (text.size(), want));
    }
}

#[test]
fn utf8() {
    let same = |text: &[u8]| {
        use o3::data::bytes::owned::Str;
        assert_eq!(
            Str::new(text).map(Str::text),
            str::from_utf8(text),
            "{text:x?}"
        );
    };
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

#[test]
fn short() {
    for (value, want) in [(0.05, "0.05"), (0.001, "0.001"), (-0.25, "-0.25")] {
        let mut spill = write::Spill::from(Vec::new());
        spill.run(decimal::Real::double(value).expect("finite"));
        assert_eq!(Vec::from(spill), want.as_bytes());
    }
}
