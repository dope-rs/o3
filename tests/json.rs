use o3::{
    data::bytes::{json, scan},
    proof::range,
};
use std::ptr;

#[test]
fn syntax() {
    for input in [
        " \t-12.3e+999\r\n",
        "0",
        "-0.0E-0",
        "18446744073709551616",
        r#"{"한":[null,false,true,{},[],0],"한":"\ud83d\ude00"}"#,
        r#""a\"b\\\/\b\f\n\r\t\u00e9""#,
        " [ { \"a\" : [ 1 , 2 ] , \"b\" : { } } ] ",
    ] {
        let raw = json::Raw::new(input).expect("JSON");
        assert!(ptr::eq(raw.as_ref(), input.as_bytes()));
        assert!(json::Raw::new(input.as_bytes()).is_ok());
    }
    for (input, at, cause) in [
        ("", 0, json::Cause::End),
        (" ", 1, json::Cause::End),
        ("01", 1, json::Cause::Number),
        ("-", 1, json::Cause::End),
        ("-x", 1, json::Cause::Number),
        ("+1", 0, json::Cause::Byte),
        ("1.", 2, json::Cause::End),
        ("1.x", 2, json::Cause::Number),
        (".5", 0, json::Cause::Byte),
        ("1e", 2, json::Cause::End),
        ("-2e+", 4, json::Cause::End),
        ("1e+-2", 3, json::Cause::Number),
        ("1.2.3", 3, json::Cause::Number),
        ("12345678901x", 11, json::Cause::Number),
        ("nul", 3, json::Cause::End),
        ("nulll", 4, json::Cause::Byte),
        ("falsy", 4, json::Cause::Byte),
        ("null false", 5, json::Cause::Byte),
        ("[1,]", 3, json::Cause::Byte),
        ("[,1]", 1, json::Cause::Byte),
        ("[1 2]", 3, json::Cause::Byte),
        ("[true}", 5, json::Cause::Byte),
        ("{1:2}", 1, json::Cause::Byte),
        ("{,}", 1, json::Cause::Byte),
        (r#"{"a" 0}"#, 5, json::Cause::Byte),
        (r#"{"a":}"#, 5, json::Cause::Byte),
        (r#"{"a":1,}"#, 7, json::Cause::Byte),
        (r#"{"a":1 "b":2}"#, 7, json::Cause::Byte),
        (r#"{"a"}"#, 4, json::Cause::Byte),
        ("[", 1, json::Cause::End),
        ("]", 0, json::Cause::Byte),
        ("{", 1, json::Cause::End),
        ("[[]", 3, json::Cause::End),
        ("[]]", 2, json::Cause::Byte),
        (r#"""#, 1, json::Cause::End),
        (r#""\"#, 2, json::Cause::End),
        (r#""a\"#, 3, json::Cause::End),
        (r#""\x""#, 1, json::Cause::Escape),
        (r#""\u12""#, 1, json::Cause::Escape),
        (r#""\u12g4""#, 1, json::Cause::Escape),
        (r#""\udc00""#, 1, json::Cause::Escape),
        (r#""\ud800""#, 1, json::Cause::Escape),
        (r#""\ud800\n""#, 1, json::Cause::Escape),
        (r#""ab\ud800\ud800""#, 3, json::Cause::Escape),
        ("\"\0\"", 1, json::Cause::Byte),
        ("\"\n\"", 1, json::Cause::Byte),
        ("[\"é\", é]", 7, json::Cause::Byte),
    ] {
        let want = json::Fault { at, cause };
        assert_eq!(json::Raw::new(input).err(), Some(want), "{input}");
        assert_eq!(json::Raw::new(input.as_bytes()).err(), Some(want));
    }
    let (at, cause) = (1, json::Cause::Utf8);
    let input = b"\"\xed\xa0\x80\"";
    assert_eq!(json::Raw::new(input).err(), Some(json::Fault { at, cause }));
}

#[test]
fn inner() {
    let text = br#"{"a": [1, {"b": "\u00e9"}] , "c"}"#;
    let mut ahead = scan::Ahead::<{ scan::CLEAN }>::new(text);
    let mut end = |at, room| {
        let end = json::End::value(&mut ahead, at, room);
        end.map(json::End::get)
    };
    let room = |room| range::Fitted::try_from(room).expect("room");
    assert_eq!(end(5, room(2)), Ok(26));
    let (at, cause) = (10, json::Cause::Depth);
    assert_eq!(end(5, room(1)), Err(json::Fault { at, cause }));
    assert_eq!((end(7, room(0)), end(28, room(0))), (Ok(8), Ok(32)));
    let (at, cause) = (text.len(), json::Cause::End);
    for place in [text.len(), text.len() + 1, usize::MAX] {
        let end = end(place, range::Fitted::FULL);
        assert_eq!(end, Err(json::Fault { at, cause }));
        assert!(json::End::word(text, place).is_err());
        assert!(json::End::number(text, place).is_err());
    }
}

#[test]
fn crossed() {
    for (levels, end) in [
        (1, Err(1)),
        (127, Err(253)),
        (128, Err(255)),
        (129, Err(128)),
    ] {
        let text = format!("{}{}}}", "[".repeat(levels), "]".repeat(levels - 1));
        let mut ahead = scan::Ahead::<{ scan::CLEAN }>::new(text.as_bytes());
        let read = json::End::value(&mut ahead, 0, range::Fitted::FULL);
        let read = read.map(json::End::get);
        assert_eq!(read.map_err(|fault| fault.at), end, "{levels}");
    }
}

#[test]
fn depth() {
    for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
        let text = |levels| {
            let leaf = "[]";
            format!("{}{leaf}{}", open.repeat(levels), close.repeat(levels))
        };
        assert!(json::Raw::new(text(127).as_str()).is_ok());
        let fault = json::Raw::new(text(128).as_str()).err();
        let (at, cause) = (128 * open.len(), json::Cause::Depth);
        assert_eq!(fault, Some(json::Fault { at, cause }));
    }
}

#[test]
fn strings() {
    use o3::data::bytes::json::Strings;
    for input in [
        "[]",
        " [ ] ",
        r#"["a","b","\"","\\","\u001f","한"]"#,
        r#" [ "a", "b\u0063", "\ud83d\ude00" ] "#,
    ] {
        let list = Strings::read(input.as_bytes()).expect("array");
        assert!(ptr::eq(list.as_ref(), input));
        let own = Strings::<Vec<u8>>::try_from(list).expect("copy");
        assert_eq!(own.as_ref(), input);
        assert!(Strings::read(input).is_ok());
    }
    for input in [
        "",
        "null",
        "[",
        r#"[ "x",0]"#,
        r#"["a",]"#,
        r#"["a" "b"]"#,
        r#"["\ud800"]"#,
        r#"["\x"]"#,
        r#"["a"]]"#,
        "[]x",
        "[\"\n\"]",
        "{}",
    ] {
        assert!(Strings::read(input).is_err(), "{input}");
    }
    for input in [
        &b"[\"first\",\"\xc3\xa9\xe2\x82\"]"[..],
        b"[\"\\u0000\xf0\x90\x80",
        b"[false]\xc0",
        b"[\"x\"\xff]",
    ] {
        let fault = Strings::read(input).err();
        let want = str::from_utf8(input).err().map(json::Fault::from);
        assert_eq!(fault, want);
    }
}

#[test]
fn keep() {
    let bytes = "{\"é\": [1, null]}".as_bytes();
    let raw = json::Raw::new(bytes).expect("document");
    let again = raw;
    assert_eq!((raw.as_ref(), again.into_inner()), (bytes, bytes));
}

struct List<T>(T);

impl<T> json::Trusted for List<T> {
    type Text = T;

    fn into_text(self) -> T {
        self.0
    }
}

#[test]
fn trusted() {
    use json::Lend as _;
    use o3::data::bytes::{
        text::Front,
        write::{Jury, Scribe as _, Unread},
    };
    let raw = json::Raw::from(List("[1, 2]"));
    assert_eq!((raw.as_ref(), raw.into_inner()), (&b"[1, 2]"[..], "[1, 2]"));
    let (front, _) = Front::split("\"é\", and more".as_bytes(), 4).expect("four bytes");
    let mut jury = Jury::new();
    let mut said = Vec::new();
    let lent = json::Raw::from(List(Unread::new(front, &jury)));
    let own = json::Raw::from(List(String::from("[3]")));
    let Ok(()) = said.put((raw.lend(), (lent.lend(), own.lend())));
    assert_eq!(
        (said.as_slice(), jury.is_sure()),
        ("[1, 2]\"é\"[3]".as_bytes(), true)
    );
}

#[test]
fn escape() {
    use o3::data::bytes::json::Escape;
    for letter in '\0'..='\u{7f}' {
        use o3::data::bytes::{json::Quote, write::Scribe as _};
        let mut text = Vec::new();
        let Ok(()) = text.put(Quote(letter.encode_utf8(&mut [0; 4])));
        assert!(json::Raw::new(text.as_slice()).is_ok(), "{letter:?}");
        if let Some(tail) = text.strip_prefix(br#""\"#) {
            assert_eq!(Escape::read(tail), Some((letter, tail.len() - 1)));
        } else {
            assert_eq!(text, format!("\"{letter}\"").as_bytes());
        }
    }
    let mut units = [0; 2];
    for letter in [
        '\0',
        'é',
        '\u{d7ff}',
        '\u{e000}',
        '\u{ffff}',
        '🦀',
        '\u{10ffff}',
    ] {
        let text = letter.encode_utf16(&mut units);
        let text = text.iter().map(|unit| format!("\\u{unit:04X}"));
        let text = text.collect::<String>() + "\\";
        let tail = text.strip_prefix('\\').expect("escape");
        assert_eq!(
            Escape::read(tail.as_bytes()),
            Some((letter, tail.len() - 1))
        );
        for end in 0..tail.len() - 1 {
            let read = Escape::read(&tail.as_bytes()[..end]);
            assert!(read.is_none(), "{letter:?} {end}");
        }
    }
    for text in [
        "x",
        "U0041",
        "u12g4",
        "udc00",
        "udc00\\ud800",
        "ud800\\u0041",
        "ud800\\ud800",
        "ud800udc00",
    ] {
        assert!(Escape::read(text.as_bytes()).is_none(), "{text}");
    }
}
