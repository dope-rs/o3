use o3::{
    data::{
        self,
        bytes::{
            json,
            write::{self, swap},
        },
    },
    proof::{decimal, range, width},
};

pub mod common;

/// one phrase with each pen in a room of this size; `late` is what its letters that go as words may ask for
fn pens(phrase: impl write::Phrase + Copy, want: &[u8], late: usize, room: usize) {
    use o3::data::bytes::write::Scribe as _;
    let mut bytes = [b'.'; 600];
    let mut out = write::Window::new(&mut bytes[..room]);
    let (done, count) = (out.put(phrase), out.count());
    if want.len() <= room {
        assert_eq!((done, &bytes[..count]), (Ok(()), want));
    } else {
        use o3::proof::outcome::Dearth;
        let short = Dearth {
            need: want.len(),
            spare: room,
        };
        assert_eq!((done, count), (Err(short), 0));
    }
    let mut out = write::Spill::new(&mut bytes[..room]);
    if let Err(short) = out.fit(&phrase) {
        assert!(short.need > short.spare && out.count() == 0);
        assert!(room < phrase.most() + late, "{room}");
        out.run(phrase);
        assert!(out.is_heap() || late != 0);
    }
    assert_eq!(out.live(), want, "{room}");
    assert!(out.spare() < 4096, "written beyond its room");
    drop(out);
    assert!(bytes[room..].iter().all(|byte| *byte == b'.'));
    let mut out = Vec::with_capacity(room);
    let Ok(()) = out.put((phrase, "+"));
    let Ok(()) = out.put(phrase);
    assert_eq!(out, [want, b"+", want].concat());
}

/// a phrase behind others whose places are known when compiled, before one and at the end, in every room
fn fits(phrase: impl write::Phrase + Copy, text: &str, late: usize) {
    static HEAD: write::Fixed<32> = write::Fixed::new(b"content-length: ");
    let whole = (&HEAD, (phrase, (true, phrase)));
    let want = ["content-length: ", text, "true", text].concat();
    assert_eq!(write::Phrase::size(&whole), want.len());
    for room in 0..=want.len() + 120 {
        pens(whole, want.as_bytes(), late, room);
    }
}

/// one of each kind
#[test]
fn phrases() {
    const ROW: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
    static FIXED: write::Fixed<48> = write::Fixed::new(b"0123456789abcdef").and(b"ghijk");
    static LEAD: write::Lead<48> = write::Lead {
        text: FIXED,
        own: Some(8),
    };
    fits("", "", 0);
    fits("plain", "plain", 0);
    let parts: &[&[u8]; 3] = &[b"ab", b"", b"c"];
    fits(parts, "abc", 0);
    fits([Some("a"), None, Some("b")], "ab", 0);
    fits(&decimal::Printer::new(i64::MIN), "-9223372036854775808", 0);
    fits(&decimal::Printer::new(u128::MAX), &u128::MAX.to_string(), 0);
    fits(&FIXED, "0123456789abcdefghijk", 0);
    fits(FIXED.prefix(17), "0123456789abcdefg", 0);
    fits(&LEAD, "0123456789abcdefghijk", 0);
    fits(write::Prefix::new(ROW, 20), "0123456789abcdefghij", 0);
    fits(write::Block(ROW, range::Fitted::fixed::<5>()), "01234", 0);
    fits((true, false), "truefalse", 0);
    fits(data::Decimal::<i64, 8>(-5), "-0.00000005", 0);
    fits(
        swap::Text::<Words, TAGS>::new("<a & b>"),
        "&lt;a &amp; b>",
        21,
    );
    let long = "340282366.920938463463374607431768211455";
    fits(data::Decimal::<u128, 30>(u128::MAX), long, 0);
}

/// the room that each kind asks for: its text, and what a pen lays down behind it in whole blocks
#[test]
fn asks() {
    use o3::data::bytes::write::Phrase as _;
    static FIXED: write::Fixed<16> = write::Fixed::new(b"text");
    static LEAD: write::Lead<16> = write::Lead {
        text: FIXED,
        own: None,
    };
    let (jury, real) = (write::Jury::new(), decimal::Real::double(0.5));
    let block = write::Block(b"0123456789abcdef", range::Fitted::fixed::<2>());
    let numbers = [
        decimal::Printer::new(0u8).most(),
        decimal::Printer::new(0u32).most(),
        decimal::Printer::new(0u128).most(),
        real.expect("finite").most(),
    ];
    assert_eq!(numbers, [5, 21, 39, 48]);
    let texts = [
        "text".most(),
        json::Quote("text").most(),
        unread(b"text", 4, &jury).most(),
        write::Prefix::new(b"text", 4).most(),
        (&FIXED).most(),
        (&LEAD).most(),
        block.most(),
        true.most(),
    ];
    assert_eq!(texts, [4, 6, 20, 20, 19, 16, 16, 9]);
}

/// what is text goes into a string too, behind what is there
#[test]
fn string() {
    use o3::data::bytes::{text::Str, write::Scribe as _};
    let (mut out, jury) = (String::from("+"), write::Jury::new());
    let one = decimal::Printer::new(7u8);
    let real = decimal::Real::double(0.5).expect("finite");
    let lent = unread(b"b", 1, &jury);
    let marks = (
        json::Text("c\n"),
        (
            swap::Text::<Words, TAGS>::new("<"),
            (json::Text(lent), (lent, Str::from("d"))),
        ),
    );
    let Ok(()) = out.put((
        [&one],
        (
            Some(String::from("a")),
            (
                decimal::Printer::new(8u8),
                (true, (real, (data::Decimal::<_, 1>(9u8), marks))),
            ),
        ),
    ));
    assert_eq!(out, r"+7a8true0.50.9c\n&lt;bbd");
}

/// what a text says when it stands in a string of JSON
fn spelled(text: &str) -> String {
    let letter = |letter: char| match letter {
        '"' | '\\' => format!("\\{letter}"),
        '\n' => "\\n".to_owned(),
        '\0'..' ' => format!("\\u{:04x}", u32::from(letter)),
        _ => letter.to_string(),
    };
    text.chars().map(letter).collect()
}

/// what may not stand in a string of JSON goes as a word, in a text and in one that nobody has read
#[test]
fn quoted() {
    let mut jury = write::Jury::new();
    for text in [
        "",
        "a",
        "\u{e9}",
        "a \"b\" & more than sixteen",
        "\u{1}\u{1}\n\n\u{1}\u{1}\u{1}\u{1}",
    ] {
        let said = spelled(text);
        let late = match said.len() - text.len() {
            0 => 0,
            more => 2 * more + 7,
        };
        fits(json::Quote(text), &format!("\"{said}\""), late);
        for room in 0..2 * said.len() + 16 {
            let both = (json::Text(text), json::Text(text));
            pens(both, said.repeat(2).as_bytes(), late, room);
        }
        let whole = [text, "\" and behind it another"].concat();
        let lent = unread(whole.as_bytes(), text.len(), &jury);
        fits((lent, json::Text(lent)), &[text, &said].concat(), late);
    }
    assert!(jury.is_sure());
}

const TAGS: u128 = !(1 << b'&' | 1 << b'<');

struct Words;

impl swap::Words<TAGS> for Words {
    const LIST: &'static [(u8, &'static str)] = &[(b'&', "&amp;"), (b'<', "&lt;")];
}

fn unread<'a>(whole: &'a [u8], size: usize, jury: &'a write::Jury) -> write::Unread<'a> {
    use o3::data::bytes::text::Front;
    let (front, _) = Front::split(whole, size).expect("inside");
    write::Unread::new(front, jury)
}

/// a letter that goes as a word, or one of several bytes, or a byte that is none, at each place of a text
#[test]
fn placed() {
    const CLEAN: &str = "abcdefghijklmnopqrstuvwxyz 0123456789ABCDEFGHIJ";
    for (len, at) in (0..=CLEAN.len()).flat_map(|len| (0..=len).map(move |at| (len, at))) {
        for mark in [
            "",
            "\"",
            "\n\\",
            "\u{e9}",
            "\u{1f980}\"",
            "\u{e9}\u{1}",
            "\u{e9}\u{d55c}\u{1f980}\u{d55c}\u{e9}\u{e9}\"\u{d55c}\u{1f980}",
        ] {
            let text = [&CLEAN[..at], mark, &CLEAN[at..len]].concat();
            let whole = [&text, "\0\0\"\u{e9}"].concat().into_bytes();
            let mut wrong = whole.clone();
            wrong[at] = 0xff;
            for (whole, count) in [(whole, text.len()), (wrong, at)] {
                let mut jury = write::Jury::new();
                let (bare, said) = (&text[..count], spelled(&text[..count]));
                let lent = unread(&whole, text.len(), &jury);
                let want = [&said, "|", bare, "|"].concat();
                for room in [0, want.len(), want.len() + 16, 500] {
                    pens(
                        (json::Text(lent), ("|", (lent, "|"))),
                        want.as_bytes(),
                        500,
                        room,
                    );
                }
                assert_eq!(jury.is_sure(), count == text.len());
            }
        }
    }
}

/// texts of each length behind each other in blocks that are longer than they are
#[test]
fn blocks() {
    const ROW: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
    for (size, len) in (0..=32).flat_map(|size| (0..=size + 1).map(move |len| (size, len))) {
        let (row, count) = (&ROW[..size], len.min(size));
        let want = [&row[..count], b",", &row[..count], b";"].concat();
        let part = write::Prefix::new(row, len);
        for room in [0, want.len(), want.len() + 40] {
            pens((part, (",", (part, ";"))), &want, 0, room);
            let part = write::Block(ROW, range::Fitted::try_from(count).expect("within"));
            pens((part, (",", (part, ";"))), &want, 0, room);
        }
    }
}

/// texts put together when compiled, empty, short, full and longer than a block
#[test]
fn fixed() {
    const ALL: &[u8; 64] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ+/";
    const HALF: write::Fixed<16> = write::Fixed::new(b"0123").and(b"").and(b"4567");
    static TEXTS: [write::Fixed<64>; 5] = [
        write::Fixed::BLANK,
        write::Fixed::BLANK.join(&HALF),
        write::Fixed::new(b"0123456789abcdef"),
        write::Fixed::new(b"0123456789abcdef").and(b"ghijklmnopqrstuvw"),
        write::Fixed::new(ALL),
    ];
    for (text, len) in TEXTS.iter().zip([0, 8, 16, 33, 64]) {
        assert_eq!(
            (text.as_bytes(), text.len(), text.is_empty()),
            (&ALL[..len], len, len == 0)
        );
        for part in 0..=len + 1 {
            let count = part.min(len);
            let want = [&ALL[..len], &ALL[..count], &ALL[..len]].concat();
            for room in [0, want.len(), 2 * want.len() + 32] {
                pens((text, (text.prefix(part), text)), &want, 0, room);
            }
        }
    }
}

fn number<T: width::Bitwidth + ToString>(value: T) {
    let (text, printer) = (value.to_string(), decimal::Printer::new(value));
    let phrase = ("<", (&printer, (">", &printer)));
    let want = format!("<{text}>{text}");
    for room in [want.len(), write::Phrase::most(&phrase)] {
        pens(phrase, want.as_bytes(), 0, room);
    }
}

/// numbers of each length and each type
#[test]
fn numbers() {
    use std::iter::successors;
    let powers = successors(Some(1u64), |n| n.checked_mul(10));
    let edges = powers.flat_map(|n| [n - 1, n, n + 1, n.wrapping_mul(9)]);
    let shifts = (0..64).flat_map(|shift| [1u64 << shift, (1 << shift) - 1]);
    for n in edges.chain(shifts).chain(0..1100).chain([u64::MAX]) {
        number(n as u8);
        number(n as i8);
        number(n as u16);
        number(n as i16);
        number(n as u32);
        number(n as i32);
        number(n);
        number(n as i64);
        number(-(n as i64 >> 1));
        number(u128::from(n) << 60);
        number(-(i128::from(n) << 60));
    }
}

/// a float as few digits, with a point or with a power where that is shorter
#[test]
fn reals() {
    for (value, want) in [
        (0.0, "0"),
        (-0.0, "-0.0"),
        (5.0, "5"),
        (-1200.0, "-1200"),
        (12.75, "12.75"),
        (0.05, "0.05"),
        (0.0001, "0.0001"),
        (0.00001, "0.00001"),
        (0.000001, "1e-6"),
        (-1.5e-7, "-1.5e-7"),
        (0.000012345678901234568, "0.000012345678901234568"),
        (0.1 + 0.2, "0.30000000000000004"),
        (1234567890123.4567, "1234567890123.4568"),
        (12345678901234567.0, "12345678901234568"),
        (1e16, "10000000000000000"),
        (1e17, "1e17"),
        (1.7976931348623157e308, "1.7976931348623157e308"),
        (-2.2250738585072014e-308, "-2.2250738585072014e-308"),
        (5e-324, "5e-324"),
    ] {
        fits(decimal::Real::double(value).expect("finite"), want, 0);
    }
}

/// pens on one place, one behind the other: what each writes stands where it was put, and counts if it is kept
#[test]
fn windows() {
    let mut dice = common::Dice::default();
    for _ in 0..4_000 {
        let (mut bytes, mut end, size) = ([b'.'; 48], 0, dice.below(41));
        let mut want = Vec::new();
        for _ in 0..4 {
            use o3::data::bytes::write::Scribe as _;
            let mut out = write::Window::over(&mut bytes[..size][end as usize..], &mut end);
            let (room, mut more, mut held) = (out.spare(), Vec::new(), Vec::new());
            for _ in 0..dice.below(6) {
                let word = dice.word().to_le_bytes();
                let (kind, piece) = (dice.below(4), &word[..dice.below(9)]);
                let spare = room - more.len();
                assert_eq!((out.count(), out.spare()), (more.len(), spare));
                let need = if kind == 0 { 3 } else { piece.len() };
                let done = match kind {
                    0 => out.hold::<3>().map(|place| {
                        held.push((more.len(), place));
                        more.extend([0; 3]);
                    }),
                    1 => out.room(need).map(|place| {
                        place.copy_from_slice(piece);
                        more.extend(piece);
                    }),
                    2 => {
                        let mut trial = out.trial();
                        assert_eq!(trial.put(piece).is_ok(), need <= spare);
                        let count = trial.count();
                        more.extend(&piece[..count]);
                        assert!(out.room(count).is_ok_and(|place| place == &piece[..count]));
                        continue;
                    }
                    _ => out.put(piece).map(|()| more.extend(piece)),
                };
                let short = done.map_err(|short| (short.need, short.spare));
                assert_eq!(
                    short,
                    if need <= spare {
                        Ok(())
                    } else {
                        Err((need, spare))
                    }
                );
            }
            for (at, place) in held {
                *place = *b"[-]";
                more[at..][..3].copy_from_slice(b"[-]");
            }
            if dice.below(3) != 0 {
                out.keep();
                want.extend(more);
            }
            assert_eq!(bytes[..end as usize], want);
        }
        assert!(bytes[size..].iter().all(|byte| *byte == b'.'));
    }
}

/// a text in a lent window, and on the heap from the moment on when it does not fit, beside a vector
#[test]
fn spills() {
    let mut dice = common::Dice::default();
    for _ in 0..6_000 {
        let (mut bytes, mut end, size) = ([b'.'; 40], 1, dice.below(24));
        let mut text = write::Spill::over(&mut bytes[1..][..size], &mut end);
        let (mut want, mut most) = (Vec::new(), 0);
        for _ in 0..dice.below(10) {
            let word = dice.word().to_le_bytes();
            let piece = &word[..dice.below(9)];
            let len = want.len() + piece.len();
            match dice.below(5) {
                0 => {
                    let count = dice.below(24);
                    text.truncate(count);
                    want.truncate(count);
                    continue;
                }
                1 => text.reserve(piece.len()),
                2 => {
                    let place = text.room(piece.len());
                    assert!(most.max(len) <= size || place.iter().all(|byte| *byte == 0));
                    place.copy_from_slice(piece);
                    want.extend(piece);
                }
                3 if text.fit(&piece).is_err() => {
                    assert!(text.spare() < piece.len());
                    continue;
                }
                3 => want.extend(piece),
                _ => {
                    text.run(piece);
                    want.extend(piece);
                }
            }
            most = most.max(len);
            assert_eq!((text.is_heap(), text.count()), (most > size, want.len()));
            assert!(text.live() == want && text.spare() + want.len() >= len);
        }
        let is_heap = most > size;
        match dice.below(3) {
            0 => {
                let count = want.len();
                assert_eq!(text.finish(), if is_heap { Err(want) } else { Ok(count) });
                assert_eq!(end as usize, 1 + if is_heap { 0 } else { count });
            }
            1 => assert_eq!(Vec::from(text), want),
            _ => drop(text),
        }
        assert!(bytes[0] == b'.' && bytes[1 + size..].iter().all(|byte| *byte == b'.'));
    }
}

/// bits of any width behind a text, up to so many bytes; of more it tells how many they were, and none is there
#[test]
fn packed() {
    let mut dice = common::Dice::default();
    for (most, spare) in [(0, 0), (1, 1), (5, 7), (8, 15), (100, 127)] {
        for (size, room) in
            (0..=2 * spare + 9).flat_map(|size| [0, spare + 9, spare + 10].map(|room| (size, room)))
        {
            let mut window = vec![b'.'; room];
            let mut text = write::Spill::new(&mut window);
            text.run("ab");
            let mut bits = text.bits(most);
            let (mut want, mut left, mut run) = (vec![0; size], 8 * size, 0);
            while left != 0 {
                let width = left.min(1 + dice.below(24));
                if run + width > 56 {
                    bits.flush();
                    run = 0;
                }
                let code = dice.word() % (1 << width);
                bits.put(code, width as u32);
                for (at, bit) in (8 * size - left..).zip((0..width).map(|at| code >> at & 1)) {
                    want[at / 8] |= (bit as u8) << (at % 8);
                }
                (left, run) = (left - width, run + width);
            }
            let short = bits.finish().map_err(|short| (short.need, short.spare));
            assert_eq!(
                short,
                if size <= spare {
                    Ok(())
                } else {
                    Err((size, spare))
                }
            );
            want.truncate(if size <= spare { size } else { 0 });
            assert_eq!(text.is_heap(), room < spare + 10);
            assert_eq!(text.live(), [&b"ab"[..], &want].concat());
        }
    }
}
