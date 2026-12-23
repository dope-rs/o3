use o3::{
    proof::{Primal as _, decimal, outcome, width},
    store::vector,
};
use std::{fmt, num};

pub mod common;

#[test]
fn parts() {
    type Number = decimal::Parsing<i64, decimal::Signs, decimal::Liberal, decimal::Prelude>;
    let mut number = Number::BLANK;
    assert!(matches!(number.read(b"-"), Ok(b"")));
    assert!(
        matches!(number.finish(), Err(decimal::Absence::Scarcity(outcome::Dry, at)) if at.get() == 1)
    );
    for part in ["", "92233720368", "54775808"] {
        assert!(matches!(number.read(part.as_bytes()), Ok(b"")));
    }
    assert!(matches!(number.read(b",;"), Ok(b",;")));
    assert!(matches!(number.finish(), Ok(i64::MIN)));

    let mut plus = Number::BLANK;
    assert!(matches!(plus.read(b"+"), Ok(b"")));
    assert!(matches!(plus.read(b"-1"), Ok(b"-1")));
    assert_eq!(plus.split().0.get(), 1);
}

#[test]
fn failures() {
    type Number = decimal::Parsing<u128, decimal::Signless, decimal::Liberal, decimal::Entire>;
    let mut sign = Number::BLANK;
    assert!(matches!(
        sign.read(b"+1"),
        Err(decimal::Loss::Signage(b'+'))
    ));
    let mut octet = Number::BLANK;
    assert!(matches!(
        octet.read(b"12\xff3"),
        Err(decimal::Loss::Octet(outcome::Errant(255)))
    ));
    let (at, value, ()) = octet.split();
    assert_eq!((at.get(), value), (2, 12));

    let mut carry = Number::BLANK;
    let six = decimal::Glyph::parse(b'6').expect("digit");
    assert!(matches!(
        carry.read(b"340282366920938463463374607431768211456x"),
        Err(decimal::Loss::Surfeit((), last)) if last == six
    ));
    let (at, value, ()) = carry.split();
    assert_eq!((at.get(), value), (38, u128::MAX / 10));
}

#[test]
fn faults() {
    use o3::proof::decimal::{At, Polarity};

    type Whole<T> = decimal::Parsing<T, decimal::Signs, decimal::Liberal, decimal::Entire>;
    assert!(
        matches!(Whole::<u8>::parse(b""), Err(decimal::Error::End(decimal::Absence::Scarcity(_, at))) if at.get() == 0)
    );
    assert!(
        matches!(Whole::<i8>::parse(b"-"), Err(decimal::Error::End(decimal::Absence::Scarcity(_, at))) if at.get() == 1)
    );
    assert_eq!(Whole::<u8>::parse(b"+7").expect("signed"), 7);
    assert!(matches!(
        Whole::<u8>::parse(b"-7"),
        Err(decimal::Error::Read(At {
            offset: 0,
            cause: decimal::Loss::Signage(b'-'),
            ..
        }))
    ));
    assert!(matches!(
        Whole::<i8>::parse(b"1x999"),
        Err(decimal::Error::Read(At {
            offset: 1,
            cause: decimal::Loss::Octet(outcome::Errant(b'x')),
            ..
        }))
    ));

    let last = decimal::Glyph::parse(b'9').expect("digit");
    assert!(
        matches!(Whole::<i8>::parse(b"-129x"), Err(decimal::Error::Read(At {
        offset: 3, cause: decimal::Loss::Surfeit((), digit), sign: Polarity::Subtract,
    })) if digit == last)
    );
}

#[test]
fn fraction() {
    type Fraction = decimal::Parsing<i8, decimal::Signs, decimal::Canon, decimal::Scales<2>>;
    type Empty =
        decimal::Parsing<i8, decimal::Signs, decimal::Canon, decimal::Precise<0, decimal::Modest>>;
    for sign in [b"+", b"-"] {
        let mut part = Fraction::BLANK;
        part.read(sign).expect("sign");
        assert!(matches!(part.finish(), Err(decimal::Absence::Bare(_))));
        let mut empty = Empty::BLANK;
        empty.read(sign).expect("sign");
        assert!(matches!(empty.finish(), Err(decimal::Absence::Bare(_))));
    }
    let mut part = Fraction::BLANK;
    part.read(b"05").expect("hundredths");
    assert_eq!(part.finish().expect("two digits"), 5);
}

#[test]
fn extremes() {
    use std::{
        fmt::{Debug, Display},
        num::{
            NonZeroI8, NonZeroI16, NonZeroI32, NonZeroI128, NonZeroIsize, NonZeroU16, NonZeroU32,
            NonZeroU64, NonZeroUsize,
        },
    };

    fn limits<T: width::Bitwidth + Display + Debug>(lo: T, hi: T) {
        type Whole<W> = decimal::Parsing<W, decimal::Signs, decimal::Liberal, decimal::Entire>;
        for number in [lo, hi] {
            let parsed = Whole::<T>::parse(number.to_string());
            assert!(matches!(parsed, Ok(value) if value == number), "{number}");
        }
    }

    limits(i8::MIN, i8::MAX);
    limits(i16::MIN, i16::MAX);
    limits(i32::MIN, i32::MAX);
    limits(i64::MIN, i64::MAX);
    limits(isize::MIN, isize::MAX);
    limits(i128::MIN, i128::MAX);
    limits(u8::MIN, u8::MAX);
    limits(u16::MIN, u16::MAX);
    limits(u32::MIN, u32::MAX);
    limits(u64::MIN, u64::MAX);
    limits(usize::MIN, usize::MAX);
    limits(u128::MIN, u128::MAX);
    limits(NonZeroI8::MIN, NonZeroI8::MAX);
    limits(NonZeroI16::MIN, NonZeroI16::MAX);
    limits(NonZeroI32::MIN, NonZeroI32::MAX);
    limits(num::NonZeroI64::MIN, num::NonZeroI64::MAX);
    limits(NonZeroIsize::MIN, NonZeroIsize::MAX);
    limits(NonZeroI128::MIN, NonZeroI128::MAX);
    limits(num::NonZeroU8::MIN, num::NonZeroU8::MAX);
    limits(NonZeroU16::MIN, NonZeroU16::MAX);
    limits(NonZeroU32::MIN, NonZeroU32::MAX);
    limits(NonZeroU64::MIN, NonZeroU64::MAX);
    limits(NonZeroUsize::MIN, NonZeroUsize::MAX);
    limits(num::NonZeroU128::MIN, num::NonZeroU128::MAX);
    type Wide = decimal::Parsing<u128, decimal::Signs, decimal::Liberal, decimal::Prelude>;
    let mut wide = Wide::BLANK;
    let text = b"340282366920938463463374607431768211455!";
    assert!(matches!(wide.read(text), Ok(b"!")));
    assert!(matches!(wide.finish(), Ok(u128::MAX)));
}

#[test]
fn spelling() {
    type Signed = decimal::Parsing<i8, decimal::Minus, decimal::Canon, decimal::Entire>;
    let mut high = Signed::BLANK;
    assert!(matches!(high.read(b"128"), Err(decimal::Loss::Surfeit(..))));
    let mut minus = Signed::BLANK;
    minus.read(b"-0").expect("tentative zero");
    assert!(matches!(
        minus.finish(),
        Err(decimal::Absence::Subzero((), ()))
    ));
    let mut zero = Signed::BLANK;
    zero.read(b"0").expect("zero");
    assert!(matches!(zero.read(b"1"), Err(decimal::Loss::Padded(()))));

    type Whole =
        decimal::Parsing<num::NonZeroU8, decimal::Added, decimal::Liberal, decimal::Entire>;
    assert!(matches!(
        Whole::parse(b"+000"),
        Err(decimal::Error::End(decimal::Absence::Vanish(
            (),
            outcome::Dry
        )))
    ));
}

#[test]
fn figures() {
    use o3::proof::outcome::Clipped;

    type Mills = decimal::Parsing<u16, decimal::Signless, decimal::Liberal, decimal::Scales<3>>;
    let mut mills = Mills::BLANK;
    mills.read(b"34").expect("fraction");
    assert!(matches!(mills.finish(), Ok(340)));

    type Pair = decimal::Parsing<
        u8,
        decimal::Signless,
        decimal::Liberal,
        decimal::Precise<2, decimal::Modest>,
    >;
    let mut pair = Pair::BLANK;
    pair.read(b"34").expect("pair");
    assert!(matches!(pair.read(b"34"), Err(decimal::Loss::Larger(()))));
    assert_eq!(pair.split().0.get(), 2);
    pair.read(b"").expect("finished pair");
    assert!(matches!(pair.finish(), Ok(34)));
    let mut half = Pair::BLANK;
    half.read(b"7").expect("partial pair");
    assert!(matches!(
        half.finish(),
        Err(decimal::Absence::Scarcity(Clipped { rest }, at)) if rest == 1 && at.get() == 1
    ));
}

#[test]
fn printed() {
    type Whole = decimal::Parsing<i128, decimal::Signs, decimal::Liberal, decimal::Entire>;
    for number in [
        i128::MIN,
        -10,
        -1,
        0,
        9,
        10,
        99,
        100,
        10i128.pow(18),
        10i128.pow(36),
        i128::MAX,
    ] {
        let printer = decimal::Printer::new(number);
        let text = vector::Borne::<u8, u8, 40, vector::Bitwise>::from(&printer);
        let expected = number.to_string();
        assert!(printer.width() == expected.len());
        assert_eq!(text.as_ref(), expected.as_bytes());
        assert!(matches!(Whole::parse(text), Ok(n) if n == number));
    }
    let largest = decimal::Printer::new(num::NonZeroU128::MAX);
    let text = vector::Borne::<u8, u8, 39, vector::Bitwise>::from(&largest);
    assert_eq!(text.as_ref(), u128::MAX.to_string().as_bytes());
}

#[test]
fn limbs() {
    for exponent in 0..=19 {
        let pivot = 10u64.pow(exponent);
        for n in [pivot - 1, pivot] {
            let printer = decimal::Printer::new(n);
            let text = vector::Borne::<u8, u16, 20, vector::Bitwise>::from(&printer);
            assert_eq!(text.as_ref(), n.to_string().as_bytes());
        }
    }
    let boundary = u128::from(u64::MAX) + 1;
    for n in [boundary - 1, boundary, boundary * 10u128.pow(19)] {
        let printer = decimal::Printer::new(n);
        let text = vector::Borne::<u8, u8, 39, vector::Bitwise>::from(&printer);
        assert_eq!(text.as_ref(), n.to_string().as_bytes());
    }
}

#[test]
fn literal() {
    use o3::proof::decimal::Number;

    const MAX: Number = Number::literal(usize::MAX);
    assert_eq!(MAX.as_str(), usize::MAX.to_string());
}

#[test]
fn tens() {
    use std::iter::successors;
    for shift in 0..64 {
        for n in [1u64 << shift, (1 << shift) - 1] {
            assert_eq!(decimal::Printer::new(n).width(), n.to_string().len());
        }
    }
    let powers = successors(Some(1u64), |n| n.checked_mul(10));
    for n in powers.flat_map(|n| [n - 1, n, n + 1]) {
        assert_eq!(decimal::Printer::new(n).width(), n.to_string().len());
    }
    assert_eq!(decimal::Printer::new(i64::MIN).width(), 20);
}

#[test]
fn eights() {
    let digits = "9081726354098172635";
    for count in 0..=digits.len() {
        for tail in [
            "",
            ",",
            ".25",
            "e5",
            " ,12345678",
            "/:0123456789",
            "\u{e9}23456789",
        ] {
            for head in [0u64, 7] {
                use o3::proof::decimal::Figures;
                let text = format!("{}{tail}", &digits[..count]);
                let want = format!("{head}{}", &digits[..count]);
                let want = want.parse::<u128>().expect("digits") as u64;
                let (mass, rest) = Figures::read(head, text.as_bytes());
                assert_eq!((mass, rest), (want, tail.as_bytes()), "{text}");
            }
        }
    }
}

fn ruled<T, S, C>(text: &str) -> Option<(T, &[u8])>
where
    T: width::Bitwidth + fmt::Debug,
    S: decimal::Sigils,
    C: decimal::Spell,
{
    let lead = decimal::Parsing::<T, S, C, decimal::Prelude>::lead(text.as_bytes());
    let mut number = decimal::Parsing::<T, S, C, decimal::Prelude>::BLANK;
    let rest = number.read(text.as_bytes()).ok();
    let read = rest.and_then(|rest| Some((number.finish().ok()?, rest)));
    assert_eq!(lead, read, "{text}");
    let mut letters = [0; 8];
    for (letter, byte) in letters.iter_mut().zip(text.bytes()) {
        *letter = byte;
    }
    let word = decimal::Parsing::<T, S, C, decimal::Prelude>::word(letters);
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let want = lead.filter(|_number| (1..8).contains(&digits));
    assert_eq!(word, want.map(|(number, _rest)| (number, digits)), "{text}");
    lead
}

fn signed<T: width::Bitwidth + fmt::Debug, S: decimal::Sigils>(text: &str) {
    use o3::proof::decimal::Minimal;
    let _ = ruled::<T, S, decimal::Canon>(text);
    let _ = ruled::<T, S, Minimal>(text);
    let _ = ruled::<T, S, decimal::Liberal>(text);
}

fn leads<T>(text: &str)
where
    T: width::Bitwidth + std::str::FromStr + fmt::Debug,
{
    signed::<T, decimal::Signless>(text);
    signed::<T, decimal::Added>(text);
    signed::<T, decimal::Minus>(text);
    signed::<T, decimal::Signs>(text);
    let sign = usize::from(text.starts_with(['-', '+']));
    let is_digit = |byte: &u8| byte.is_ascii_digit();
    let count = text.as_bytes()[sign..].iter().take_while(|b| is_digit(b));
    let (head, tail) = text.split_at(sign + count.count());
    let want = head.parse::<T>().ok().map(|value| (value, tail.as_bytes()));
    let number = ruled::<T, decimal::Signs, decimal::Liberal>(text);
    assert_eq!(number, want, "{text}");
}

#[test]
fn lead() {
    let mut texts = vec![String::new(), "-".into(), "-0".into(), "+1".into()];
    texts.extend(
        [
            "+", "+-1", "-+1", "--1", "+0", "00", "01", "-01", "+01", "007",
        ]
        .map(String::from),
    );
    for power in [7, 8, 15, 16, 31, 32, 63, 64] {
        for near in -2..=2i128 {
            texts.push(((1 << power) + near).to_string());
            texts.push((near - (1 << power)).to_string());
        }
    }
    let digits = "10000000000000000000000";
    texts.extend((1..digits.len()).map(|end| digits[..end].into()));
    texts.extend((1..digits.len()).map(|end| format!("-00{}", &digits[1..end])));
    for text in &texts {
        for tail in [
            "",
            "&b=1",
            "&b=1234567",
            "/",
            ":",
            "x",
            " ",
            "-",
            "\u{e9}",
            "%31",
        ] {
            let text = format!("{text}{tail}");
            leads::<u8>(&text);
            leads::<i8>(&text);
            leads::<u16>(&text);
            leads::<i16>(&text);
            leads::<u32>(&text);
            leads::<i32>(&text);
            leads::<u64>(&text);
            leads::<i64>(&text);
            leads::<usize>(&text);
            leads::<isize>(&text);
            leads::<u128>(&text);
            leads::<i128>(&text);
            leads::<num::NonZeroU8>(&text);
            leads::<num::NonZeroI64>(&text);
        }
    }
}

fn shown(text: &str) -> (u64, i32) {
    let text = text.trim_start_matches('-');
    let (digits, power) = text.split_once('e').unwrap_or((text, "0"));
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let digits = format!("{whole}{part}");
    let mass = digits.trim_end_matches('0');
    let zeros = (digits.len() - mass.len()) as i32;
    let power = power.parse::<i32>().expect("power") - part.len() as i32 + zeros;
    match mass {
        "" => (0, 0),
        mass => (mass.parse().expect("digits"), power),
    }
}

fn real(value: f64) {
    let text = near(decimal::Real::double(value), &format!("{value:e}"));
    assert_eq!(text.parse(), Ok(value));
    assert_eq!(text.starts_with('-'), value.is_sign_negative());
    let value = value as f32;
    if value.is_finite() {
        let text = near(decimal::Real::single(value), &format!("{value:e}"));
        assert_eq!(text.parse(), Ok(value));
    }
}

fn near(real: Option<decimal::Real>, want: &str) -> String {
    use o3::data::bytes::write::Scribe as _;
    let mut text = String::new();
    text.put(real.expect("finite")).expect("text");
    let ((mass, power), (other, step)) = (shown(&text), shown(want));
    let is_tie = mass % 2 == 0 && mass.abs_diff(other) == 1;
    assert!(power == step && (mass == other || is_tie), "{text} {want}");
    text
}

#[test]
fn reals() {
    use common::Dice;
    for level in 0..0x7ffu64 {
        for part in [0, 1, 2, (1 << 52) - 1, 1 << 51, 0x5_5555_5555_5555] {
            real(f64::from_bits(level << 52 | part));
        }
    }
    for level in 0..0xffu32 {
        for part in [0, 1, 2, (1 << 23) - 1, 1 << 22, 0x2a_aaaa] {
            real(f32::from_bits(level << 23 | part).into());
        }
    }
    let mut dice = Dice::default();
    for round in 0..200_000u64 {
        let bits = dice.word();
        if f64::from_bits(bits).is_finite() {
            real(f64::from_bits(bits));
        }
        real(-((bits >> 34) as f64) / 100.0);
        real((bits >> 24) as f64 / [1e1, 1e3, 1e6, 1e9][round as usize % 4]);
    }
    for value in [
        0.0,
        -0.0,
        0.1,
        1.0,
        5e-324,
        f64::MAX,
        f64::MIN_POSITIVE,
        1e22,
        1e23,
        9007199254740993.0,
    ] {
        real(value);
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(decimal::Real::double(value), None);
        assert_eq!(decimal::Real::single(value as f32), None);
    }
}

#[test]
fn issued() {
    let long = (0..=16).map(|power| format!("17{:0<1$}", "", power));
    let far = ["0", "1", "12", "1e-307", "1.05"].map(str::to_owned);
    for want in long.chain(far) {
        use o3::data::bytes::{json::Raw, write::Scribe as _};
        let value: f64 = want.parse().expect("a number");
        let mut text = String::new();
        let Ok(()) = text.put(decimal::Real::double(value).expect("finite"));
        assert_eq!(text.parse(), Ok(value), "{want} {text}");
        assert!(Raw::new(text.as_str()).is_ok(), "{text}");
    }
}

#[test]
fn word() {
    let edges = [0, 9, 10, 99, 100, 999, 1000, 99_999, 999_999];
    for n in (0..=999_999u32).step_by(7).chain(edges) {
        use o3::proof::range::Fitted;
        let value = Fitted::try_new(n).expect("six digits");
        let (word, count) = decimal::Printer::word::<999_999>(value);
        let bytes = word.to_le_bytes();
        let (digits, rest) = bytes.split_at(count as usize);
        assert_eq!(digits, n.to_string().as_bytes());
        assert!(rest.iter().all(|byte| *byte == 0));
    }
}
