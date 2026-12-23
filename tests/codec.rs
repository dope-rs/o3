use o3::{data::bytes::text, proof::outcome};

#[test]
fn digits() {
    use o3::data::bytes::scan::Hex;
    for byte in 0..=u8::MAX {
        use o3::proof::decimal::Printer;
        let value = char::from(byte).to_digit(16);
        let digit = Hex::parse(byte);
        assert_eq!(digit.map(|digit| u32::from(digit.get())).ok(), value);
        let small = Printer::<u8>::hex(byte);
        assert_eq!(small.as_slice(), format!("{byte:02x}").as_bytes());
        assert_eq!(Hex::pair(small), Ok(byte));
        let large = small.map(|digit| digit.to_ascii_uppercase());
        assert_eq!(Hex::pair(large), Ok(byte));
        for digits in [[byte, b'0'], [b'0', byte]] {
            assert_eq!(Hex::pair(digits).is_ok(), value.is_some());
        }
    }
    assert_eq!(Hex::parse(b'g'), Err(outcome::Errant(b'g')));
    assert_eq!(Hex::pair(*b"4g"), Err(outcome::Errant(*b"4g")));
}

#[test]
fn take() {
    for source in [&b"Fgmore"[..], b"F", b"", b"%41"] {
        use o3::proof::outcome::Dry;
        let mut broken = source;
        assert_eq!(text::Percent::take(&mut broken), Err(Dry));
        assert_eq!(broken, source);
    }
    let mut whole = b"2Frest".as_slice();
    assert_eq!(text::Percent::take(&mut whole), Ok(b'/'));
    assert_eq!(whole, b"rest");
}

#[test]
fn percent() {
    const PATH: u128 = !(1 << b'%');
    const FORM: u128 = PATH & !(1 << b'+' | 1 << b'&');
    for (source, path, form) in [
        ("", "", ""),
        ("plain", "plain", "plain"),
        ("a%2Bb%20c", "a+b c", "a+b c"),
        ("%c3%A9+é&%26", "é+é&&", "é é&&"),
    ] {
        let mut out = b"<".to_vec();
        assert!(text::Percent::decode::<PATH>(source.as_bytes(), &mut out).is_ok());
        assert_eq!(out, ["<", path].concat().as_bytes());
        assert!(text::Percent::decode::<FORM>(source.as_bytes(), &mut out).is_ok());
        assert_eq!(out, ["<", path, form].concat().as_bytes());
    }
    for (source, at) in [("%", 0), ("a%4", 1), ("%41%a", 3), ("a+%41%4g", 5)] {
        let mut out = b"<".to_vec();
        let refused = text::Percent::decode::<FORM>(source.as_bytes(), &mut out);
        assert_eq!(refused, Err(outcome::Errant(at)));
        assert_eq!(out, b"<");
    }
}

#[test]
fn base64() {
    use o3::data::bytes::write::Scribe as _;
    use std::array::from_fn;
    const SMALL: [u8; 4] = text::Base64::spell(b"o3");
    assert_eq!(&SMALL, b"bzM=");
    for (bytes, long, short) in [
        ("", "", ""),
        ("f", "Zg==", "Zg"),
        ("fo", "Zm8=", "Zm8"),
        ("foo", "Zm9v", "Zm9v"),
        ("foob", "Zm9vYg==", "Zm9vYg"),
        ("fooba", "Zm9vYmE=", "Zm9vYmE"),
        ("foobar", "Zm9vYmFy", "Zm9vYmFy"),
    ] {
        let mut out = String::new();
        let Ok(()) = out.put(text::Base64::<true>(bytes.as_bytes()));
        assert_eq!(out, long);
        let Ok(()) = out.put((" ", text::Base64::<false>(bytes.as_bytes())));
        assert_eq!(out, [long, " ", short].concat());
    }
    let all: [u8; 256] = from_fn(|at| (at * 167) as u8);
    for len in 0..=all.len() {
        let mut letters = Vec::new();
        let Ok(()) = letters.put(text::Base64::<true>(&all[..len]));
        assert_eq!(letters.len(), len.div_ceil(3) * 4);
        let mut room = [0; 256];
        let bytes = text::Base64::decode(&letters, &mut room);
        assert_eq!(bytes.expect("its own letters"), &all[..len]);
    }
}

#[test]
fn refused() {
    use o3::proof::outcome::{Dearth, Diverge};
    for (letters, at) in [
        ("Zg=", 0),
        ("Zg", 0),
        ("Zm9vYg", 4),
        ("Zg==Zg==", 0),
        ("Z===", 0),
        ("====", 0),
        ("Zh==", 0),
        ("Zm9=", 0),
        ("Zm9vZm-v", 4),
        ("Zm9vZm9v\n", 8),
        ("Zm9vZg==\n", 4),
        ("Zmé=", 0),
    ] {
        let refused = text::Base64::decode(letters.as_bytes(), &mut [0; 9]).err();
        assert_eq!(refused, Some(Diverge::Lesser(at)), "{letters}");
    }
    let mut room = [0; 4];
    let short = Dearth { need: 3, spare: 1 };
    let refused = text::Base64::decode(b"Zm9vYmFy", &mut room).err();
    assert_eq!(refused, Some(Diverge::Above(short)));
    assert!(text::Base64::decode(b"Zm9vYg==", &mut room).is_ok());
    assert_eq!(&room, b"foob");
}
