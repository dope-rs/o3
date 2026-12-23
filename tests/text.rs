use o3::data::bytes::{owned, text};
use std::num;

pub mod common;

#[test]
fn joined() {
    use o3::{
        data::bytes::text::{Joined, Size},
        proof::{Primal as _, outcome::Unequal},
    };
    const SQL: Result<owned::Str<[u8; 10]>, Size> = {
        let mut joined = Joined::BLANK;
        match joined.push(&["SELECT ", "", "한"]) {
            Ok(()) => joined.finish(),
            Err(size) => Err(size),
        }
    };
    assert_eq!(SQL.expect("query").literal(), "SELECT 한");
    let mut split = Joined::<2>::BLANK;
    split.push(&["ab", "c"]).expect("size");
    split.push(&["de"]).expect("rest");
    assert!(matches!(
        split.finish(),
        Err(Size::Mismatch(Unequal {
            target: 2,
            source: 5,
        }))
    ));
}

#[test]
fn apart() {
    use o3::proof::outcome::Diverge;
    const { assert!(text::Clean::apart(b"name", b'/').is_ok()) }
    assert!(matches!(
        text::Clean::apart(b"a/b\0", b'/'),
        Err(Diverge::Above(1))
    ));
    assert!(matches!(
        text::Clean::apart(b"a\0/", b'/'),
        Err(Diverge::Lesser(1))
    ));
    assert!(matches!(
        text::Clean::apart(b"\0", 0),
        Err(Diverge::Lesser(0))
    ));
    assert!(
        text::Clean::apart(b"", b'/')
            .expect("empty")
            .bytes()
            .is_empty()
    );
    assert!(text::Clean::read(b"a/b").is_ok());
    assert!(matches!(text::Clean::read(b"ab\0"), Err(2)));
}

#[test]
fn clean() {
    let mut name = String::from("a/b");
    let base = name.as_ptr();
    let own = text::Clean::take(&mut name).expect("clean");
    assert_eq!((own.view().bytes(), name.as_str()), (&b"a/b"[..], ""));
    assert_eq!(own.view().bytes().as_ptr(), base);
    let part: &[num::NonZeroU8] = &own.view().part()[2..];
    assert_eq!(text::Clean::from(part).bytes(), b"b");
    let mut bad = String::from("a\0b");
    assert!(matches!(text::Clean::take(&mut bad), Err(1)));
    assert_eq!(bad, "a\0b");
}

#[test]
fn fields() {
    use o3::data::bytes::text::Split;
    use std::ops::ControlFlow;

    let mut fields = text::Clean::scan(b"ab//c".as_slice(), b'/');
    for (want, at) in [(&b"ab"[..], 0), (b"", 3)] {
        let Split::More(rest) = fields.step() else {
            panic!("three parts")
        };
        let (head, start) = rest.head();
        assert_eq!((head.bytes(), start), (want, at));
        fields = rest;
    }
    let Split::Last(whole, start) = fields.step() else {
        panic!("the last part")
    };
    assert_eq!((whole.bytes(), start), (&b"ab//c"[..], 4));
    let fields = text::Clean::scan(b"ab\0/".as_slice(), b'/');
    assert!(matches!(fields.step(), Split::Nul(2)));
    let fields = text::Clean::scan(b"ab?c/".as_slice(), b'/');
    assert!(matches!(fields.until(b'?'), ControlFlow::Break(2)));
    let fields = text::Clean::scan(b"ab/?".as_slice(), b'/');
    assert!(matches!(
        fields.until(b'?'),
        ControlFlow::Continue(Split::More(_))
    ));
}

#[test]
fn affix() {
    use o3::{
        data::bytes::{
            scan::{ALPHA, Class},
            text::Affix,
        },
        proof::outcome::Dearth,
    };

    let long = [b'x'; 256];
    let short = text::Clean::read(&long[..255]).expect("clean").short();
    let short = short.expect("a name");
    assert_eq!(
        (short.bytes().len(), short.width()),
        (255, num::NonZeroU8::new(255))
    );
    let refused = text::Clean::read(&long).expect("clean").short().err();
    assert_eq!(
        refused,
        Some(Dearth {
            need: 256,
            spare: 255
        })
    );
    let word = b"tmp".map(|byte| Class::<ALPHA, true>::parse(byte).expect("letter"));
    assert_eq!(Affix::from(&word).bytes(), b"tmp");
    let empty = text::Clean::read(b"").expect("clean").short();
    assert!(empty.expect("a name").width().is_none());
}

#[test]
fn words() {
    use o3::store::vector::{Bitwise, Borne};
    use std::fmt::Write as _;

    let [high, low] = owned::Str::hex(0x2f);
    assert_eq!(owned::Str::join(&[high, low]), "2f");
    let table = owned::Str::table(b"0a-").expect("ascii");
    assert_eq!(owned::Str::join(table), "0a-");
    assert!(owned::Str::table(b"\xff").is_err());
    let mut row = owned::Str::<Borne<u8, u8, 5, Bitwise>>::prefix("a한글");
    assert_eq!(AsRef::<str>::as_ref(&row), "a한");
    write!(row, "{}", 7).expect("one is left");
    assert!(write!(row, "8").is_err());
    assert_eq!(AsRef::<str>::as_ref(&row), "a한7");
    assert!(owned::Str::new(b"\xff".as_slice()).is_err());
    assert_eq!(owned::Str::from("글").text(), "글");
}

#[test]
fn sorted() {
    use common::Dice;
    let same = |list: &[(&str, usize)]| {
        use o3::data::bytes::text::Sorted;
        let mut rows = Sorted::with_capacity(list.len());
        for (text, value) in list {
            rows.push(text, *value);
        }
        let mut want = list.to_vec();
        want.sort();
        let rows = rows.into_iter();
        assert_eq!(rows.size_hint(), (list.len(), Some(list.len())));
        assert!(rows.eq(want), "{list:?}");
    };
    let long = "0123456789abcdef";
    for (one, two) in [
        ("", "\0"),
        ("a", "a\0"),
        ("a\0", "a\0b"),
        ("a", "a\0b"),
        (long, "0123456789abcde"),
        (long, "0123456789abcdef\0"),
        ("0123456789abcdefg", "0123456789abcdefh"),
        ("0123456789abcdefg", "0123456789abcdefg"),
        ("\u{7f}", "\u{80}"),
        ("z", "한"),
    ] {
        same(&[(one, 1), (two, 0)]);
        same(&[(two, 1), (one, 0)]);
        same(&[(one, 1), (one, 0)]);
    }
    let mut dice = Dice::default();
    let letters = ["\0", "a", "b", "\u{7f}", "é", "한"];
    for round in 0..20_000 {
        let count = dice.below([4, 40, 400][round % 3]);
        let texts: Vec<_> = (0..count)
            .map(|_| {
                let shared = if round % 5 == 0 { dice.below(20) } else { 0 };
                let mut text = "a".repeat(shared);
                for _ in 0..dice.below(7) {
                    text.push_str(letters[dice.below(letters.len())]);
                }
                text
            })
            .collect();
        let mut list: Vec<_> = texts.iter().map(String::as_str).zip(0..).collect();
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
