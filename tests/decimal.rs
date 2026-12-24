use o3::{
    data,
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
    type Empty = decimal::Parsing<i8, decimal::Signs, decimal::Canon, decimal::Precise<0>>;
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
            NonZeroI8, NonZeroI16, NonZeroI32, NonZeroI128, NonZeroIsize, NonZeroU16, NonZeroUsize,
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
    limits(num::NonZeroU32::MIN, num::NonZeroU32::MAX);
    limits(num::NonZeroU64::MIN, num::NonZeroU64::MAX);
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

    type Pair = decimal::Parsing<u8, decimal::Signless, decimal::Liberal, decimal::Precise<2>>;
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
        let text = vector::Borne::<u8, u8, 40, vector::Copied>::from(&printer);
        let expected = number.to_string();
        assert!(printer.width() == expected.len());
        assert_eq!(text.as_ref(), expected.as_bytes());
        assert!(matches!(Whole::parse(text), Ok(n) if n == number));
    }
    let largest = decimal::Printer::new(num::NonZeroU128::MAX);
    let text = vector::Borne::<u8, u8, 39, vector::Copied>::from(&largest);
    assert_eq!(text.as_ref(), u128::MAX.to_string().as_bytes());
}

#[test]
fn limbs() {
    for exponent in 0..=19 {
        let pivot = 10u64.pow(exponent);
        for n in [pivot - 1, pivot] {
            let printer = decimal::Printer::new(n);
            let text = vector::Borne::<u8, u16, 20, vector::Copied>::from(&printer);
            assert_eq!(text.as_ref(), n.to_string().as_bytes());
        }
    }
    let boundary = u128::from(u64::MAX) + 1;
    for n in [boundary - 1, boundary, boundary * 10u128.pow(19)] {
        let printer = decimal::Printer::new(n);
        let text = vector::Borne::<u8, u8, 39, vector::Copied>::from(&printer);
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

fn whole<T>(text: &str)
where
    T: width::Bitwidth + std::str::FromStr + fmt::Debug,
{
    type Whole<T> = decimal::Parsing<T, decimal::Signs, decimal::Liberal, decimal::Entire>;
    let number = Whole::<T>::parse(text).ok();
    assert_eq!(number, text.parse::<T>().ok(), "{text:?}");
}

/// a text that is a number and nothing else, as std reads it
#[test]
fn wholes() {
    let mut dice = common::Dice(0x9e37_79b9_7f4a_7c15);
    for _ in 0..200_000 {
        let size = dice.below(22);
        let mut text: Vec<u8> = (0..size).map(|_| b'0' + dice.below(10) as u8).collect();
        if size != 0 && dice.below(3) == 0 {
            let at = dice.below(size);
            text[at] = b"/:0+-. x\0\x7f"[dice.below(10)];
        }
        let text = String::from_utf8(text).expect("ascii");
        whole::<u8>(&text);
        whole::<i16>(&text);
        whole::<u32>(&text);
        whole::<num::NonZeroU32>(&text);
        whole::<i64>(&text);
        whole::<u64>(&text);
        whole::<u128>(&text);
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
    let _ = ruled::<T, S, decimal::Canon>(text);
    let _ = ruled::<T, S, decimal::Minimal>(text);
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
    let mut dice = common::Dice::default();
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

fn read<T: width::Bitwidth, C: decimal::Spell, const N: usize>(text: &str) -> Option<(T, &str)> {
    let (value, rest) = data::Decimal::<T, N>::lead::<C>(text.as_bytes())?;
    Some((value.0, &text[text.len() - rest.len()..]))
}

#[test]
fn texts() {
    let price = |text| read::<i64, decimal::Liberal, 8>(text);
    for text in [
        "12.5",
        "12.50000000000",
        "1.25e1",
        "125e-1",
        "0012.5",
        "0.125E+2",
    ] {
        assert_eq!(price(text), Some((1_250_000_000, "")), "{text}");
    }
    assert_eq!(price("-0.00000001,"), Some((-1, ",")));
    assert_eq!(price("71428.50\"]"), Some((7_142_850_000_000, "\"]")));
    assert_eq!(price("92233720368.54775807"), Some((i64::MAX, "")));
    assert_eq!(price("-92233720368.54775808"), Some((i64::MIN, "")));
    assert_eq!(price("0e99999999999999999999"), Some((0, "")));
    assert_eq!(price("1e0000000000000000000001"), Some((1_000_000_000, "")));
    for text in [
        "0.000000001",
        "92233720368.54775808",
        "-92233720368.54775809",
        "1e11",
        "1e99999999999999999999",
        "1e-9",
        "",
        "-",
        ".",
        "e1",
        "1e",
        "1e+",
        "+1",
        "x",
    ] {
        assert_eq!(price(text), None, "{text}");
    }
    assert_eq!(price(".5"), Some((50_000_000, "")));
    assert_eq!(price("5."), Some((500_000_000, "")));
    for text in [".5", "5.", "05", "00", "-05.5", "5.e1"] {
        assert_eq!(read::<i64, decimal::Minimal, 8>(text), None, "{text}");
    }
    assert_eq!(read::<i64, decimal::Minimal, 8>("-0.0"), Some((0, "")));
    assert_eq!(read::<i64, decimal::Canon, 8>("-0.0"), None);
    assert_eq!(read::<i64, decimal::Canon, 8>("-0.0e2"), None);
    assert_eq!(read::<u64, decimal::Liberal, 8>("-1"), None);
    assert_eq!(read::<num::NonZeroU64, decimal::Liberal, 2>("0.00"), None);
}

struct Text {
    minus: bool,
    whole: String,
    part: Option<String>,
    power: Option<String>,
}

fn digits(dice: &mut common::Dice) -> String {
    let count = match dice.below(8) {
        0 => dice.below(45),
        _ => dice.below(12),
    };
    let few = dice.below(3) == 0;
    let digit = |_| match dice.below(if few { 3 } else { 12 }) {
        digit @ 1..10 => char::from(b'0' + digit as u8),
        _ => '0',
    };
    (0..count).map(digit).collect()
}

impl Text {
    fn new(dice: &mut common::Dice) -> Self {
        Self {
            minus: dice.below(4) == 0,
            whole: digits(dice),
            part: (dice.below(4) != 0).then(|| digits(dice)),
            power: (dice.below(6) == 0).then(|| (dice.below(40) as i64 - 20).to_string()),
        }
    }

    fn model(&self, places: i64, strict: bool) -> Option<(bool, String)> {
        let whole = &self.whole;
        let part = self.part.as_deref().unwrap_or("");
        if whole.len() + part.len() == 0 {
            return None;
        }
        let padded = whole.len() > 1 && whole.starts_with('0');
        if strict && (whole.is_empty() || padded || self.part.as_deref() == Some("")) {
            return None;
        }
        let power = self.power.as_deref().unwrap_or("0");
        let mut shift = places + power.parse::<i64>().ok()? - part.len() as i64;
        let mut all = format!("{whole}{part}");
        while shift < 0 && all.len() > 1 && all.ends_with('0') {
            all.pop();
            shift += 1;
        }
        let all = all.trim_start_matches('0');
        if all.is_empty() {
            return Some((self.minus, "0".into()));
        }
        let zeros = usize::try_from(shift).ok()?;
        (zeros < 60).then(|| (self.minus, format!("{all}{}", "0".repeat(zeros))))
    }
}

impl fmt::Display for Text {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(if self.minus { "-" } else { "" })?;
        out.write_str(&self.whole)?;
        if let Some(part) = &self.part {
            write!(out, ".{part}")?;
        }
        if let Some(power) = &self.power {
            write!(out, "e{power}")?;
        }
        Ok(())
    }
}

fn compare<T: width::Bitwidth + fmt::Display + std::str::FromStr, const N: usize>(turns: u32) {
    let mut dice = common::Dice::default();
    for _ in 0..turns {
        let text = Text::new(&mut dice);
        let long = format!("{text},next");
        for strict in [false, true] {
            let real = if strict {
                read::<T, decimal::Minimal, N>(&long)
            } else {
                read::<T, decimal::Liberal, N>(&long)
            };
            let want = text.model(N as i64, strict).and_then(|(minus, all)| {
                if minus && T::MINUS == 0 {
                    return None;
                }
                let sign = if minus && all != "0" { "-" } else { "" };
                format!("{sign}{all}").parse::<T>().ok()
            });
            assert_eq!(real.is_some(), want.is_some(), "{text} {strict}");
            if let (Some((real, rest)), Some(want)) = (real, want) {
                assert_eq!((real.to_string(), rest), (want.to_string(), ",next"));
            }
        }
    }
}

#[test]
fn readings() {
    compare::<i64, 8>(60_000);
    compare::<i64, 0>(20_000);
    compare::<i64, 18>(20_000);
    compare::<u64, 19>(20_000);
    compare::<u64, 20>(20_000);
    compare::<u128, 18>(40_000);
    compare::<i128, 16>(40_000);
    compare::<i128, 38>(20_000);
    compare::<u8, 2>(20_000);
}

fn plain(minus: bool, mass: u128, places: usize) -> String {
    let digits = format!("{mass:0>width$}", width = places + 1);
    let (whole, part) = digits.split_at(digits.len() - places);
    let part = part.trim_end_matches('0');
    let point = if part.is_empty() { "" } else { "." };
    format!("{}{whole}{point}{part}", if minus { "-" } else { "" })
}

fn back<const N: usize>(turns: u32) {
    use o3::data::bytes::write::{Phrase as _, Scribe as _};
    let mut dice = common::Dice::default();
    for turn in 0..turns {
        let word = u128::from(dice.word()) << 64 | u128::from(dice.word());
        let mut mass = word % 10u128.pow(turn % 39) % (1 << 126);
        if turn % 5 == 0 {
            let zeros = 10u128.pow(dice.below(38) as u32);
            mass = mass / zeros * zeros;
        }
        let value = data::Decimal::<i128, N>(mass as i128);
        let minus = data::Decimal::<i128, N>(-(mass as i128));
        for (value, sign) in [(value, false), (minus, mass != 0)] {
            let want = plain(sign, mass, N);
            assert_eq!(value.to_string(), want);
            assert_eq!(value.size(), want.len());
            let mut text = String::new();
            let Ok(()) = text.put((value, "!"));
            assert_eq!(text.strip_suffix('!'), Some(want.as_str()));
            let back = read::<i128, decimal::Canon, N>(&want);
            assert_eq!(back, Some((value.0, "")), "{want}");
            use o3::data::bytes::write::Spill;
            let mut room = [0; 9];
            let mut spill = Spill::new(&mut room);
            spill.run(("[", (value, "]")));
            assert_eq!(spill.live(), format!("[{want}]").as_bytes());
            let (double, single) = (value.to_f64(), value.to_f32());
            assert_eq!(Ok(double), want.parse(), "{want}");
            assert_eq!(Ok(single), want.parse(), "{want}");
            assert!(double.is_sign_negative() == sign && single.is_sign_negative() == sign);
        }
        if let Ok(few) = i64::try_from(mass) {
            let value = data::Decimal::<i64, N>(-few);
            assert_eq!(value.to_string(), minus.to_string());
            assert_eq!(value.to_f64(), minus.to_f64());
            assert_eq!(value.to_f32(), minus.to_f32());
        }
    }
}

#[test]
fn writings() {
    back::<0>(4_000);
    back::<1>(4_000);
    back::<2>(4_000);
    back::<8>(20_000);
    back::<9>(4_000);
    back::<16>(8_000);
    back::<17>(4_000);
    back::<18>(8_000);
    back::<22>(4_000);
    back::<23>(4_000);
    back::<30>(4_000);
    back::<37>(4_000);
    back::<38>(4_000);
}

#[test]
fn halves() {
    let mut dice = common::Dice::default();
    for _ in 0..60_000 {
        let bits = dice.word() as u32 % (0x5f00_0000 - 0x3800_0000) + 0x3800_0000;
        let low = f32::from_bits(bits);
        let middle = f64::midpoint(low.into(), low.next_up().into());
        let text = format!("{middle:.38}");
        for less in [0, 1] {
            let Some((mass, _)) = read::<i128, decimal::Liberal, 38>(&text) else {
                continue;
            };
            let value = data::Decimal::<i128, 38>(mass - less);
            let want = value.to_string().parse();
            assert_eq!(Ok(value.to_f32()), want, "{text} {less}");
        }
        let cut = (middle * 1e8) as i64;
        for near in cut.saturating_sub(2)..=cut.saturating_add(2) {
            let value = data::Decimal::<i64, 8>(near);
            let text = value.to_string();
            assert_eq!(Ok(value.to_f32()), text.parse(), "{text}");
            assert_eq!(Ok(value.to_f64()), text.parse(), "{text}");
        }
    }
}
