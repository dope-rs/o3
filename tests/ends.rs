//! the first and the last number of its type, given to every function that takes one

use o3::proof::range;

#[test]
fn bytes() {
    use o3::data::bytes::{
        scan::{ALL, Ahead},
        write::Fixed,
    };
    static WORD: Fixed<16> = Fixed::new(b"abc");
    for len in [3, 4, usize::MAX] {
        use o3::{
            data::bytes::write::{Prefix, Scribe as _, Spill},
            proof::range::Slice,
        };
        let mut text = Vec::new();
        let Ok(()) = text.put((Prefix::new(b"abc", len), WORD.prefix(len)));
        assert_eq!(text, b"abcabc");
        let mut room = [0; 8];
        let mut spill = Spill::new(&mut room);
        spill.run("abc");
        spill.truncate(len);
        assert_eq!(spill.live(), b"abc");
        assert_eq!(Slice::<4>::prefix(b"abc").bytes(), b"abc");
        assert_eq!(range::Degree::<7>::mask(len).get(), len & 7);
    }
    let mut ahead = Ahead::<ALL>::new(b"abc");
    for at in [4, 63, 64, usize::MAX - 64, usize::MAX, 0] {
        assert_eq!(ahead.cut(at), (at == 0).then_some("abc"));
        assert_eq!(ahead.marks(at), [0; 2]);
        assert_eq!(ahead.advance(), 0);
    }
    for sep in 0..=u8::MAX {
        use o3::data::bytes::text::Clean;
        assert!(Clean::apart(b"a\0b", sep).is_err());
        assert!(Clean::apart(b"", sep).is_ok());
    }
}

#[test]
fn rows() {
    use o3::data::{line::Rows, queue::Queue};
    let mut queue = Queue::<u8, 4>::BLANK;
    let mut rows = Rows::<u8, 1>::BLANK;
    for number in [0, u32::MAX - 1, u32::MAX] {
        use o3::data::set::Bits;
        assert!(rows.key(number).is_none() && rows.find::<0>(number).is_none());
        let at = number as usize;
        assert!(queue.get(at).is_none() && queue.get_mut(at).is_none());
        assert_eq!(Bits(1).after(number), Some(0));
        assert_eq!(Bits(0).after(number), None);
    }
    assert!(queue.get_mut(usize::MAX).is_none());
}

#[test]
fn numbers() {
    use o3::proof::{
        decimal::Figures,
        range::{Fitted, Tenure},
    };
    use std::time::Duration;
    type Five = Fitted<u32, range::Degree<5>>;
    assert!(Five::try_new(u128::MAX).is_err() && Five::try_new(i128::MIN).is_err());
    assert!(Five::try_new(-1i64).is_err() && Five::try_new(5u8).is_ok());
    let longest = Tenure::try_new(Duration::MAX).expect("a time");
    assert_eq!(longest.ceil(), Err(Duration::MAX));
    let (_, rest) = Figures::read(u64::MAX, &[b'9'; 100]);
    assert!(rest.is_empty() && Figures::word([u8::MAX; 8]).1 == 0);
    for year in [i32::MIN, 0, i32::MAX] {
        use o3::data::Date;
        assert_eq!(Date::new(year, u8::MAX, u8::MAX), None);
        assert_eq!(Date::new(year, 0, 1), None);
    }
}

#[test]
fn letters() {
    use o3::{data::Decimal, proof::decimal::Liberal};
    let (long, small) = ("9".repeat(50), format!("0.{}1", "0".repeat(60)));
    for text in [
        "1e99999999999999",
        "0e-9999999999999",
        "1e-2147483648",
        "1e2147483647",
        &long,
        &small,
        "-",
        "",
        ".",
        "e",
        "1e",
        "1e+",
    ] {
        use o3::proof::decimal::{Canon, Minimal};
        let text = text.as_bytes();
        let wide = Decimal::<u128, 38>::lead::<Canon>(text);
        assert!(wide.is_none_or(|(_, rest)| rest.len() < text.len()));
        let usual = Decimal::<i64, 8>::lead::<Liberal>(text);
        assert!(usual.is_none_or(|(_, rest)| rest.len() < text.len()));
        let least = Decimal::<u8, 0>::lead::<Minimal>(text);
        assert!(least.is_none_or(|(value, _)| value.0 < 10));
    }
    for value in [i128::MIN, -1, 0, i128::MAX] {
        let text = Decimal::<i128, 38>(value).to_string();
        let back = Decimal::<i128, 38>::lead::<Liberal>(text.as_bytes());
        assert!(back.is_some_and(|(back, rest)| back.0 == value && rest.is_empty()));
        let whole = Decimal::<i128, 0>(value);
        assert_eq!(whole.to_string(), value.to_string());
        assert_eq!(whole.to_f64(), value as f64);
    }
}
