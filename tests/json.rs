use o3::data::bytes::json;

pub mod common;

/// RFC 8259 by the letter: what is left behind a value and its blanks
fn value(text: &[u8]) -> Option<&[u8]> {
    let text = blank(text);
    let rest = match text {
        [b'"', rest @ ..] => string(rest)?,
        [open @ (b'[' | b'{'), rest @ ..] => list(*open, blank(rest))?,
        _ => {
            let words = [&b"true"[..], b"false", b"null"];
            let word = words.iter().find_map(|word| text.strip_prefix(*word));
            word.or_else(|| number(text))?
        }
    };
    Some(blank(rest))
}

fn blank(text: &[u8]) -> &[u8] {
    let is_solid = |byte: &u8| !b" \t\r\n".contains(byte);
    &text[text.iter().position(is_solid).unwrap_or(text.len())..]
}

fn list(open: u8, mut text: &[u8]) -> Option<&[u8]> {
    let end = [open + 2];
    if let Some(rest) = text.strip_prefix(&end) {
        return Some(rest);
    }
    loop {
        if open == b'{' {
            let name = string(blank(text).strip_prefix(b"\"")?)?;
            text = blank(name).strip_prefix(b":")?;
        }
        text = value(text)?;
        if let Some(rest) = text.strip_prefix(&end) {
            return Some(rest);
        }
        text = text.strip_prefix(b",")?;
    }
}

fn string(mut text: &[u8]) -> Option<&[u8]> {
    loop {
        text = match text {
            [b'"', rest @ ..] => return Some(rest),
            [b'\\', b'u', ..] => match unit(text)? {
                (0xd800..0xdc00, rest) => match unit(rest)? {
                    (0xdc00..0xe000, rest) => rest,
                    _ => return None,
                },
                (0xdc00..0xe000, _) => return None,
                (_, rest) => rest,
            },
            [b'\\', letter, rest @ ..] if br#""\/bfnrt"#.contains(letter) => rest,
            [b'\\' | ..0x20, ..] | [] => return None,
            [_, rest @ ..] => rest,
        }
    }
}

fn unit(text: &[u8]) -> Option<(u32, &[u8])> {
    let (digits, rest) = text.strip_prefix(b"\\u")?.split_at_checked(4)?;
    let mut digits = digits.iter().map(|digit| char::from(*digit).to_digit(16));
    let unit = digits.try_fold(0, |unit, digit| Some(unit << 4 | digit?))?;
    Some((unit, rest))
}

fn number(text: &[u8]) -> Option<&[u8]> {
    let text = text.strip_prefix(b"-").unwrap_or(text);
    let mut rest = text.strip_prefix(b"0").or_else(|| digits(text))?;
    if let Some(part) = rest.strip_prefix(b".") {
        rest = digits(part)?;
    }
    if let [b'e' | b'E', power @ ..] = rest {
        rest = digits(match power {
            [b'+' | b'-', power @ ..] | power => power,
        })?;
    }
    Some(rest)
}

fn digits(text: &[u8]) -> Option<&[u8]> {
    let count = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
    (count != 0).then(|| &text[count..])
}

/// a text of pieces between two others is JSON, or a list of strings, where the letter says so
fn every([head, tail]: [&str; 2], pieces: &str, most: usize) {
    for text in common::Texts::new(pieces, most).0 {
        let whole = [head, &text, tail].concat();
        let is_right = value(whole.as_bytes()).is_some_and(<[u8]>::is_empty);
        assert_eq!(json::Raw::new(whole.as_str()).is_ok(), is_right, "{whole}");
        let list = blank(whole.as_bytes()).strip_prefix(b"[").map(blank);
        let is_list = is_right && list.is_some_and(is_strings);
        assert_eq!(
            json::Strings::read(whole.as_str()).is_ok(),
            is_list,
            "{whole}"
        );
    }
}

/// whether nothing but strings stands before the end of a list
fn is_strings(mut text: &[u8]) -> bool {
    while let [b'"', rest @ ..] = text {
        let Some(rest) = string(rest).map(blank) else {
            return false;
        };
        let more = rest.strip_prefix(b",").map(blank);
        text = more.unwrap_or(rest);
    }
    text.starts_with(b"]")
}

#[test]
fn grammar() {
    for around in [["", ""], ["[", "]"], ["{", "}"]] {
        every(around, "[|]|{|}|,|:|\"a\"|\"b\":1|0", 4);
    }
    let letters = "a|longer than sixteen|\"|\\|\\n|\\/|\\u00e9|\\ud83d|\\ude00|\\u12g4|\x1f|\x7f|é";
    every(["\"", "\""], letters, 4);
    every(["", ""], "-|0|1|12345678|.|e|E|+|nul|l|fals|y", 4);
}

/// a blank, alone or behind another, at each place where one may stand, and any other letter below them
#[test]
fn blanks() {
    let (map, list) = ("_{_\"a\"_:_[_0_,_true_,_[_]_]_}_", "_[_\"a\"_,_\"b\"_]_");
    for text in [map, list] {
        for ((at, _), letter) in text
            .match_indices('_')
            .flat_map(|at| ('\0'..='!').map(move |letter| (at, letter)))
        {
            for first in ["", " ", "\n"] {
                let text = format!("{}{first}{letter}{}", &text[..at], &text[at..]);
                let text = text.replace('_', "");
                let is_blank = "\t\n\r ".contains(letter);
                assert_eq!(json::Raw::new(text.as_str()).is_ok(), is_blank, "{text:?}");
                let is_list = is_blank && text.contains('b');
                assert_eq!(
                    json::Strings::read(text.as_str()).is_ok(),
                    is_list,
                    "{text:?}"
                );
            }
        }
    }
}

/// where a text stops being JSON, and why
#[test]
fn faults() {
    for (text, at, cause) in [
        (" ", 1, json::Cause::End),
        ("+1", 0, json::Cause::Byte),
        ("nul", 3, json::Cause::End),
        ("trux", 3, json::Cause::Byte),
        ("[:]", 1, json::Cause::Byte),
        ("falsy", 4, json::Cause::Byte),
        ("nulll", 4, json::Cause::Byte),
        ("null false", 5, json::Cause::Byte),
        ("01", 1, json::Cause::Number),
        ("-", 1, json::Cause::End),
        ("-x", 1, json::Cause::Number),
        ("1.", 2, json::Cause::End),
        ("1.x", 2, json::Cause::Number),
        ("-2e+", 4, json::Cause::End),
        ("1e+-2", 3, json::Cause::Number),
        ("1.2.3", 3, json::Cause::Number),
        ("12345678901x", 11, json::Cause::Number),
        ("[1,]", 3, json::Cause::Byte),
        ("[1 2]", 3, json::Cause::Byte),
        ("[true}", 5, json::Cause::Byte),
        ("[[]", 3, json::Cause::End),
        ("[]]", 2, json::Cause::Byte),
        ("{", 1, json::Cause::End),
        ("{ 1:2}", 2, json::Cause::Byte),
        (r#"{"a" 0}"#, 5, json::Cause::Byte),
        (r#"{"a":1,}"#, 7, json::Cause::Byte),
        (r#"""#, 1, json::Cause::End),
        (r#""\"#, 2, json::Cause::End),
        (r#""a\"#, 3, json::Cause::End),
        ("\"\n\"", 1, json::Cause::Byte),
        ("[\"é\", é]", 7, json::Cause::Byte),
        (r#""\u12g4""#, 1, json::Cause::Escape),
        (r#""ab\ud800\ud800""#, 3, json::Cause::Escape),
    ] {
        use o3::data::bytes::json::Fault;
        let fault = json::Raw::new(text).err();
        assert_eq!(fault, Some(Fault { at, cause }), "{text}");
    }
}

/// as deep as lists and maps may lie in each other and one deeper, and each closed by the end of the other kind
#[test]
fn nested() {
    for depth in [1, 63, 64, 65, 127, 128, 129] {
        let is_map = |at: &usize| at % 3 == 1;
        let open = |at: usize| if is_map(&at) { "{\"\":" } else { "[" };
        let shut = |at: usize| if is_map(&at) { '}' } else { ']' };
        let head: String = (0..depth).map(open).collect();
        let tail: String = (0..depth).rev().map(shut).collect();
        let text = format!("{head}\"\"{tail}");
        let read = |text: &str| {
            json::Raw::new(text)
                .err()
                .map(|fault| (fault.at, fault.cause))
        };
        let last = head.trim_end_matches("{\"\":").trim_end_matches('[');
        let deep = (depth > 128).then_some((last.len(), json::Cause::Depth));
        assert_eq!(read(&text), deep, "{depth}");
        for at in text.len() - depth..text.len() {
            let other = ['}', ']'][usize::from(text.as_bytes()[at] == b'}')];
            let text = format!("{}{other}{}", &text[..at], &text[at + 1..]);
            assert_eq!(read(&text), deep.or(Some((at, json::Cause::Byte))));
        }
    }
}

/// a value, a word and a number out of a longer text, which need not be one that is JSON or UTF-8 as a whole
#[test]
fn inside() {
    use o3::data::bytes::{
        json::End,
        scan::{Ahead, CLEAN},
    };
    let text = b"{\"a\": [1, {\"b\": \"\\u00e9\"}] , \"c\"} \"\xed\"";
    let (mut ahead, last) = (Ahead::<CLEAN>::new(text), text.len());
    for (at, room, want) in [
        (5, 2, Ok(26)),
        (5, 1, Err((10, json::Cause::Depth))),
        (7, 0, Ok(8)),
        (28, 0, Ok(32)),
        (34, 0, Err((35, json::Cause::Utf8))),
        (last, 0, Err((last, json::Cause::End))),
        (usize::MAX, 0, Err((last, json::Cause::End))),
    ] {
        use o3::proof::range::Fitted;
        let room = Fitted::try_from(room).expect("room");
        let end = End::value(&mut ahead, at, room).map(End::get);
        assert_eq!(end.map_err(|fault| (fault.at, fault.cause)), want, "{at}");
    }
    assert!(End::word(text, last).is_err() && End::number(text, usize::MAX).is_err());
}

/// what stands behind a backslash, one letter or one unit of UTF-16 or two; and what is written for a letter
#[test]
fn escapes() {
    use o3::data::bytes::json::Escape;
    let letters = b"\"\\/bfnrt".iter().zip("\"\\/\x08\x0c\n\r\t".chars());
    let mut plain: Vec<_> = (0..=u8::MAX).map(|_| None).collect();
    for (letter, means) in letters {
        plain[usize::from(*letter)] = Some((means, 1));
    }
    plain[usize::from(b'u')] = Some(('A', 5));
    for byte in 0..=u8::MAX {
        let tail = [byte, b'0', b'0', b'4', b'1'];
        assert_eq!(Escape::read(&tail), plain[usize::from(byte)]);
    }
    for digits in common::Texts::new("0|g", 4).0 {
        let want = (digits == "0000").then_some(('\0', 5));
        assert_eq!(Escape::read(format!("u{digits}").as_bytes()), want);
    }
    for unit in 0..=u16::MAX {
        let want = char::from_u32(unit.into()).map(|letter| (letter, 5));
        assert_eq!(Escape::read(format!("u{unit:04x}").as_bytes()), want);
        assert_eq!(Escape::read(format!("u{unit:04X}\\").as_bytes()), want);
    }
    for (high, low) in [
        (0xd800, 0xdc00),
        (0xd83d, 0xde00),
        (0xdbff, 0xdfff),
        (0xd800, 0xd800),
        (0xd800, 0x41),
    ] {
        let text = format!("u{high:04x}\\u{low:04x}");
        let want = char::decode_utf16([high, low]).next().and_then(Result::ok);
        assert_eq!(
            Escape::read(text.as_bytes()),
            want.map(|letter| (letter, 11))
        );
        assert_eq!(Escape::read(text.replace('\\', "").as_bytes()), None);
        assert_eq!(Escape::read(&text.as_bytes()[..text.len() - 1]), None);
    }
    for letter in '\0'..='\x7f' {
        use o3::data::bytes::{json::Quote, write::Scribe as _};
        let mut text = String::new();
        let Ok(()) = text.put(Quote(letter.encode_utf8(&mut [0; 4])));
        let bare = text
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'));
        let bare = bare.expect("quotes");
        assert!(json::Raw::new(text.as_str()).is_ok(), "{text}");
        match bare.strip_prefix('\\') {
            Some(tail) => assert_eq!(Escape::read(tail.as_bytes()), Some((letter, tail.len()))),
            None => assert!(bare.chars().eq([letter])),
        }
    }
}

struct List<T>(T);

impl<T> json::Trusted for List<T> {
    type Text = T;

    fn into_text(self) -> T {
        self.0
    }
}

/// JSON is what was read or what an author vouches for, and it is lent as it stands
#[test]
fn lent() {
    use json::Lend as _;
    use o3::data::bytes::{
        text::Front,
        write::{Jury, Scribe as _, Unread},
    };
    let text = "[\"é\", \"\"]";
    let (raw, list) = (json::Raw::new(text), json::Strings::read(text));
    let (raw, list) = (raw.expect("JSON"), list.expect("strings"));
    let own = json::Strings::<Vec<u8>>::try_from(list).expect("memory");
    assert_eq!([raw.into_inner(), list.as_ref(), own.as_ref()], [text; 3]);
    let mut jury = Jury::new();
    let mut said = Vec::new();
    let (front, _) = Front::split(b"[1] and more", 3).expect("three bytes");
    let unread = json::Raw::from(List(Unread::new(front, &jury)));
    let Ok(()) = said.put((raw.lend(), (unread.lend(), raw.as_ref())));
    assert_eq!(
        (said, jury.is_sure()),
        ([text, "[1]", text].concat().into(), true)
    );
}
