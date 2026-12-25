use o3::{
    data,
    proof::{Primal as _, decimal, width},
};
use std::{fmt, num};

pub mod common;

type Whole<T> = decimal::Parsing<T, decimal::Signs, decimal::Liberal, decimal::Entire>;
type Front<T, S, C> = decimal::Parsing<T, S, C, decimal::Prelude>;

/// how many letters a rule takes of a text, in one piece or in two, and what it comes to
fn says<T, S, C, G>(_: decimal::Parsing<T, S, C, G>, cases: &[(&str, &str)])
where
    T: width::Bitwidth + fmt::Debug,
    S: decimal::Sigils + fmt::Debug,
    C: decimal::Spell + fmt::Debug,
    G: decimal::Taking + fmt::Debug,
{
    let read = |pieces: [&str; 2]| {
        let mut number = decimal::Parsing::<T, S, C, G>::BLANK;
        let mut losses = pieces
            .iter()
            .filter_map(|piece| number.read(piece.as_bytes()).err());
        let loss = losses.next().map(|loss| format!("{loss:?}"));
        let count = number.split().0.get();
        let end = || match number.finish() {
            Ok(value) => format!("{value:?}"),
            Err(absence) => format!("{absence:?}"),
        };
        format!("{count} {}", loss.unwrap_or_else(end))
    };
    for (text, want) in cases {
        for at in (0..=text.len()).take_while(|at| !text[..*at].contains(',')) {
            let said = read([&text[..at], &text[at..]]);
            assert!(said.starts_with(want), "{text} at {at}: {said}");
        }
    }
}

/// each rule, and each way to break it
#[test]
fn rules() {
    let above = "340282366920938463463374607431768211456";
    says(
        Whole::<u128>::BLANK,
        &[(above, "38 Surfeit((), Glyph(54))")],
    );
    says(
        Whole::<u8>::BLANK,
        &[
            ("", "0 Scarcity(Dry, Locus(0))"),
            ("+", "1 Scarcity(Dry, Locus(1))"),
            ("+007", "4 7"),
            ("-7", "0 Signage(45)"),
            ("7+", "1 Octet(Errant(43))"),
            ("256", "2 Surfeit((), Glyph(54))"),
        ],
    );
    says(
        Whole::<i8>::BLANK,
        &[
            ("-128", "4 -128"),
            ("-129", "3 Surfeit((), Glyph(57))"),
            ("128", "2 Surfeit((), Glyph(56))"),
        ],
    );
    says(
        Whole::<num::NonZeroU8>::BLANK,
        &[("+00", "3 Vanish((), Dry)")],
    );
    type Few<S, C> = decimal::Parsing<i8, S, C, decimal::Entire>;
    says(
        Few::<decimal::Signless, decimal::Liberal>::BLANK,
        &[("+1", "0 Signage(43)"), ("-1", "0 Signage(45)")],
    );
    says(
        Few::<decimal::Added, decimal::Liberal>::BLANK,
        &[("+1", "2 1"), ("-1", "0 Signage(45)")],
    );
    says(
        Few::<decimal::Minus, decimal::Canon>::BLANK,
        &[
            ("+1", "0 Signage(43)"),
            ("-1", "2 -1"),
            ("-0", "2 Subzero((), ())"),
            ("01", "1 Padded(())"),
        ],
    );
    says(
        Few::<decimal::Minus, decimal::Minimal>::BLANK,
        &[("-0", "2 0"), ("01", "1 Padded(())")],
    );
    says(
        Front::<u8, decimal::Signless, decimal::Liberal>::BLANK,
        &[("12,3", "2 12"), (",", "0 Scarcity(Dry, Locus(0))")],
    );
    use o3::proof::decimal::{Polarity, Precise, Scales};
    type Two<C> = decimal::Parsing<u8, decimal::Signless, C, Precise<2>>;
    says(
        Two::<decimal::Liberal>::BLANK,
        &[
            ("04", "2 4"),
            ("345", "2 Larger(())"),
            ("3", "1 Scarcity(Clipped { rest: Fitted { value: 1,"),
            ("3x", "1 Octet(Errant(120))"),
        ],
    );
    says(Two::<decimal::Canon>::BLANK, &[("03", "1 Padded(())")]);
    type Mills<S> = decimal::Parsing<i16, S, decimal::Canon, Scales<3>>;
    says(
        Mills::<decimal::Signs>::BLANK,
        &[
            ("", "0 0"),
            ("034", "3 34"),
            ("34", "2 340"),
            ("3456", "3 Larger(())"),
            ("-34", "3 -340"),
            ("-0", "2 Subzero((), ())"),
            ("+", "1 Bare(Ok(()))"),
            ("-", "1 Bare(Err(()))"),
        ],
    );
    for (text, want) in [
        ("", "End(Scarcity(Dry, Locus(0)))"),
        (
            "1x9",
            "Read(At { offset: 1, sign: Additive, cause: Octet(Errant(120)) })",
        ),
        (
            "-129x",
            "Read(At { offset: 3, sign: Subtract, cause: Surfeit((), Glyph(57)) })",
        ),
    ] {
        let fault = Whole::<i8>::parse(text).err();
        assert_eq!(format!("{:?}", fault.expect("no number")), want);
    }
    let mut minus = Mills::<decimal::Minus>::BLANK;
    assert!(minus.read(b"-12").is_ok());
    let (taken, mass, sign) = minus.split();
    let want = (3, 12, Polarity::Subtract);
    assert_eq!((taken.get(), mass, sign), want);
    type Part = decimal::Parsing<u16, decimal::Signless, decimal::Liberal, Scales<3>>;
    for (text, want) in [
        ("", None),
        ("5", Some(500)),
        ("05", Some(50)),
        ("0", Some(0)),
    ] {
        let mut part = Part::BLANK;
        assert!(part.read(text.as_bytes()).is_ok() && part.fraction().ok() == want);
    }
}

/// the quick readings say what the reading letter by letter says, or that they do not know
fn quick<T, S, C>(text: &str)
where
    T: width::Bitwidth + fmt::Debug,
    S: decimal::Sigils,
    C: decimal::Spell,
{
    let mut slow = Front::<T, S, C>::BLANK;
    let rest = slow.read(text.as_bytes()).ok();
    let want = rest.and_then(|rest| Some((slow.finish().ok()?, rest)));
    let lead = Front::<T, S, C>::lead(text.as_bytes());
    assert_eq!(lead, want, "{text}");
    let mut letters = [0; 8];
    for (letter, byte) in letters.iter_mut().zip(text.bytes()) {
        *letter = byte;
    }
    let count = text.bytes().take_while(u8::is_ascii_digit).count();
    let is_few = (1..8).contains(&count);
    let want = want.filter(|_| is_few).map(|(value, _)| (value, count));
    let word = Front::<T, S, C>::word(letters);
    assert_eq!(word, want, "{text}");
}

fn quicker<T: width::Bitwidth + fmt::Debug, S: decimal::Sigils>(text: &str) {
    quick::<T, S, decimal::Canon>(text);
    quick::<T, S, decimal::Minimal>(text);
    quick::<T, S, decimal::Liberal>(text);
}

fn quickest<T: width::Bitwidth + fmt::Debug>(text: &str) {
    quicker::<T, decimal::Signless>(text);
    quicker::<T, decimal::Added>(text);
    quicker::<T, decimal::Minus>(text);
    quicker::<T, decimal::Signs>(text);
}

/// signs, zeros in front and other digits, in all orders
#[test]
fn short() {
    use common::Texts;
    for text in Texts::new("0|2|9|+|-|x", 5).0 {
        quickest::<u8>(&text);
        quickest::<i8>(&text);
    }
    for text in ["1234567,", "12345678", "123456789"] {
        quickest::<i32>(text);
    }
}

/// a text that is a sign and digits, or less, is read as std reads it, and a number is written as it writes it
fn same<T: width::Bitwidth + std::str::FromStr + fmt::Display + fmt::Debug>(text: &str) {
    let want = text.parse::<T>().ok();
    assert_eq!(Whole::<T>::parse(text).ok(), want, "{text}");
    for tail in ["", ",", "x12345678"] {
        let long = [text, tail].concat();
        assert!(want.is_none() || Whole::<T>::parse(&long).is_ok() == tail.is_empty());
        let front = Front::<T, decimal::Signs, decimal::Liberal>::lead(long.as_bytes());
        assert_eq!(front, want.map(|value| (value, tail.as_bytes())), "{long}");
    }
    if let Some(value) = want {
        use o3::store::vector::{Borne, Copied};
        let (printer, want) = (decimal::Printer::new(value), value.to_string());
        let letters = Borne::<u8, u8, 40, Copied>::from(&printer);
        assert_eq!(
            (letters.as_ref(), printer.width().get()),
            (want.as_bytes(), want.len())
        );
    }
}

/// around the powers of two and of ten, where types end and where a number gets longer
#[test]
fn types() {
    let twos = (0..128).map(|power| 1u128 << power);
    let near = twos.chain((0..39).map(|power| 10u128.pow(power)));
    let near = near.flat_map(|n| [n - 1, n, n + 1]).chain([u128::MAX]);
    let above = "340282366920938463463374607431768211456".to_owned();
    for text in near.map(|n| n.to_string()).chain([above]) {
        for sign in ["", "-", "+0"] {
            use std::num::{
                NonZeroI8, NonZeroI16, NonZeroI32, NonZeroI64, NonZeroI128, NonZeroIsize,
                NonZeroU16, NonZeroU32, NonZeroU64, NonZeroU128, NonZeroUsize,
            };
            let text = [sign, &text].concat();
            same::<u8>(&text);
            same::<u16>(&text);
            same::<u32>(&text);
            same::<u64>(&text);
            same::<u128>(&text);
            same::<usize>(&text);
            same::<i8>(&text);
            same::<i16>(&text);
            same::<i32>(&text);
            same::<i64>(&text);
            same::<i128>(&text);
            same::<isize>(&text);
            same::<num::NonZeroU8>(&text);
            same::<NonZeroU16>(&text);
            same::<NonZeroU32>(&text);
            same::<NonZeroU64>(&text);
            same::<NonZeroU128>(&text);
            same::<NonZeroUsize>(&text);
            same::<NonZeroI8>(&text);
            same::<NonZeroI16>(&text);
            same::<NonZeroI32>(&text);
            same::<NonZeroI64>(&text);
            same::<NonZeroI128>(&text);
            same::<NonZeroIsize>(&text);
        }
    }
}

/// digits up to nineteen, and each byte that is none behind them
#[test]
fn figures() {
    use o3::proof::decimal::Figures;
    let digits = b"9081726354098172635";
    for (count, byte) in (0..=19).flat_map(|count| (0..=u8::MAX).map(move |byte| (count, byte))) {
        if byte.is_ascii_digit() {
            continue;
        }
        let text = [&digits[..count], &[byte], b"12345678"].concat();
        let want = digits[..count]
            .iter()
            .fold(0, |mass, digit| 10 * mass + u64::from(digit - b'0'));
        assert_eq!(Figures::read(0, &text), (want, &text[count..]));
        assert_eq!(Figures::read(0, &text[..count]), (want, &[][..]));
        let short = &text[..=count];
        assert_eq!(Figures::read(0, short), (want, &short[count..]));
    }
    assert_eq!(Figures::read(7, &digits[..12]).0, 7_908_172_635_409);
    for n in 0..1000 {
        assert_eq!(Figures::three(n), *format!("{n:03}").as_bytes());
    }
}

/// what a constant and a pen take of a number
#[test]
fn letters() {
    use o3::proof::decimal::Number;
    for n in (0..999_999)
        .step_by(37)
        .chain([9, 10, 99, 100, 999, 1000, 999_999])
    {
        use o3::proof::range::Fitted;
        let value = Fitted::try_new(n).expect("six digits");
        let (word, count) = decimal::Printer::word::<999_999>(value);
        let word = word.to_le_bytes();
        let (letters, rest) = word.split_at(count as usize);
        assert_eq!(
            (letters, rest.iter().max()),
            (n.to_string().as_bytes(), Some(&0))
        );
        assert_eq!(Number::literal(n as usize).as_str(), n.to_string());
    }
    assert_eq!(Number::literal(usize::MAX).as_str(), usize::MAX.to_string());
    for byte in 0..=u8::MAX {
        assert_eq!(
            decimal::Printer::<u8>::hex(byte),
            *format!("{byte:02x}").as_bytes()
        );
    }
}

/// the digits of a text and the power of ten behind the last one that is not zero
fn shown(text: &str) -> (u64, i32) {
    let (digits, power) = text.split_once('e').unwrap_or((text, "0"));
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let all = [whole.trim_start_matches('-'), part].concat();
    let left = all.trim_end_matches('0');
    let zeros = (all.len() - left.len()) as i32 - part.len() as i32;
    let mass = left.parse().unwrap_or(0);
    (
        mass,
        if mass == 0 {
            0
        } else {
            power.parse::<i32>().expect("a power") + zeros
        },
    )
}

/// the text of a float means it, in as few digits as std needs; of two such that are as near it is the even one
fn near<T: std::str::FromStr + PartialEq + fmt::LowerExp>(value: T, real: Option<decimal::Real>) {
    use o3::data::bytes::write::Scribe as _;
    let mut text = String::new();
    let Ok(()) = text.put(real.expect("finite"));
    let means = |text: &str| text.parse().is_ok_and(|back: T| back == value);
    assert!(means(&text), "{text}");
    let ((mass, power), all) = (shown(&format!("{value:e}")), format!("{value:.60e}"));
    let digits = all
        .split('e')
        .next()
        .expect("digits")
        .replace(['-', '.'], "");
    let (front, rest) = digits.split_at(mass.to_string().len());
    let even = front.parse::<u64>().expect("digits").next_multiple_of(2);
    let sign = if text.starts_with('-') { "-" } else { "" };
    let is_half = rest.trim_end_matches('0') == "5" && means(&format!("{sign}{even}e{power}"));
    let want = if is_half { even } else { mass };
    assert_eq!(shown(&text), (want, power), "{text} {value:e}");
}

/// floats around each power of two, and by chance
#[test]
fn reals() {
    let mut dice = common::Dice::default();
    let both = |value: f64| {
        near(value, decimal::Real::double(value));
        let value = value as f32;
        if value.is_finite() {
            near(value, decimal::Real::single(value));
        }
    };
    for level in 0..0x7ffu64 {
        for part in [0, 1, 2, (1 << 52) - 1, 1 << 51, 0x5_5555_5555_5555] {
            both(f64::from_bits(level << 52 | part));
        }
        for part in [0, 1, 2, (1 << 23) - 1, 1 << 22, 0x2a_aaaa] {
            both(f32::from_bits((level as u32 % 0xff) << 23 | part).into());
        }
        let word = dice.word();
        both(-f64::from_bits(level << 52 | word >> 12));
        both((word >> 24) as f64 / [1e1, 1e3, 1e6, 1e9][dice.below(4)]);
    }
    // where quarters are all that lies between two whole numbers, `.25` is as near to `.2` as to `.3`
    for quarter in 0..100 {
        both(2f64.powi(50) + f64::from(quarter) / 4.0);
        both(2f64.powi(21) + f64::from(quarter) / 4.0);
    }
    // a short number half way between two floats is the text of the even one alone
    for (bits, power) in (0..24).flat_map(|power| [(53, power), (24, power)]) {
        let first = ((1 << bits) / 5u64.pow(power)) | 1;
        for odd in (first..=2 * first).step_by(2).take(8) {
            let middle = format!("{odd}e{power}");
            let double: f64 = middle.parse().expect("a float");
            let single: f32 = middle.parse().expect("a float");
            for value in [double.next_down(), double, double.next_up()] {
                both(value);
            }
            for value in [single.next_down(), single, single.next_up()] {
                both(value.into());
            }
        }
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(decimal::Real::double(value), None);
        assert_eq!(decimal::Real::single(value as f32), None);
    }
}

fn read<T, C, const N: usize>(text: &str) -> Option<(T, &[u8])>
where
    T: width::Bitwidth,
    C: decimal::Spell,
{
    let (value, rest) = data::Decimal::<T, N>::lead::<C>(text.as_bytes())?;
    Some((value.0, rest))
}

fn digits(dice: &mut common::Dice) -> String {
    let (count, few) = (
        dice.below(12) * [1, 1, 1, 4][dice.below(4)],
        [3, 12][dice.below(2)],
    );
    let digit = |_| [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0][dice.below(few)].to_string();
    (0..count).map(digit).collect()
}

/// what each rule reads of one number in one spelling
fn spell<T, const N: usize>([sign, whole, point, part]: [&str; 4], power: i32)
where
    T: width::Bitwidth + std::str::FromStr + fmt::Debug,
{
    let e = match power {
        0 => String::new(),
        _ => format!("e{power}"),
    };
    let text = format!("{sign}{whole}{point}{part}{e}\u{e9}");
    let all = [whole, part].concat();
    let left = all.trim_end_matches('0');
    let zeros = N as i32 + power - part.len() as i32 + (all.len() - left.len()) as i32;
    let units = match left.trim_start_matches('0') {
        "" => Some(format!("{sign}0")),
        left => (0..60)
            .contains(&zeros)
            .then(|| format!("{sign}{left}{}", "0".repeat(zeros as usize))),
    };
    let units = units.and_then(|units| units.parse().ok());
    let want = units
        .filter(|_| !all.is_empty())
        .map(|units| (units, "\u{e9}".as_bytes()));
    assert_eq!(read::<T, decimal::Liberal, N>(&text), want, "{text}");
    let is_odd = whole.len() > 1 && whole.starts_with('0');
    let is_plain = !whole.is_empty() && !is_odd && point.is_empty() == part.is_empty();
    let want = want.filter(|_| is_plain);
    assert_eq!(read::<T, decimal::Minimal, N>(&text), want, "{text}");
    let want = want.filter(|_| sign.is_empty() || !left.is_empty());
    assert_eq!(read::<T, decimal::Canon, N>(&text), want, "{text}");
}

/// all short spellings, those that a rule refuses too, and long ones, of which some have more places than `N`
fn spelled<T, const N: usize>(dice: &mut common::Dice)
where
    T: width::Bitwidth + std::str::FromStr + fmt::Debug,
{
    const FEW: [&str; 6] = ["", "0", "5", "00", "05", "50"];
    for (whole, part) in FEW.iter().flat_map(|whole| FEW.map(|part| (*whole, part))) {
        for (sign, power) in ["", "-"]
            .iter()
            .flat_map(|sign| [0, 1, -1].map(|e| (*sign, e)))
        {
            spell::<T, N>([sign, whole, ".", part], power);
            if part.is_empty() {
                spell::<T, N>([sign, whole, "", part], power);
            }
        }
    }
    for _ in 0..3_000 {
        let sign = ["", "", "", "-"][dice.below(4)];
        let power = [0, 0, 0, dice.below(40) as i32 - 20][dice.below(4)];
        spell::<T, N>([sign, &digits(dice), ".", &digits(dice)], power);
    }
}

#[test]
fn spellings() {
    let mut dice = common::Dice::default();
    spelled::<i64, 8>(&mut dice);
    spelled::<i64, 0>(&mut dice);
    spelled::<u64, 19>(&mut dice);
    spelled::<u64, 20>(&mut dice);
    spelled::<u128, 18>(&mut dice);
    spelled::<i128, 38>(&mut dice);
    for (text, want) in [
        ("92233720368.54775807", Some(i64::MAX)),
        ("92233720368.54775808", None),
        ("-92233720368.54775808", Some(i64::MIN)),
        ("-92233720368.54775809", None),
        ("0e99999999999999999999", Some(0)),
        ("1E+0000000000000000000001", Some(1_000_000_000)),
        ("1e99999999999999999999", None),
        ("1e-99999999999999999999", None),
        ("-", None),
        ("e1", None),
        ("1e", None),
        ("1e+", None),
        ("+1", None),
    ] {
        let value = read::<_, decimal::Liberal, 8>(text);
        assert_eq!(value.map(|(value, _)| value), want, "{text}");
    }
}

/// units of the `N`th place as a text, which means them and the nearest floats
fn written<const N: usize>(dice: &mut common::Dice) {
    for turn in 0..3_000 {
        let word = u128::from(dice.word()) << 64 | u128::from(dice.word());
        let mass = word % 10u128.pow(turn % 39) % (1 << 126);
        let zeros = [1, 10u128.pow(dice.below(38) as u32)][dice.below(2)];
        let mass = (mass / zeros * zeros) as i128;
        for mass in [mass, -mass] {
            let value = data::Decimal::<i128, N>(mass);
            let text = value.to_string();
            let digits = format!("{:0>1$}", mass.unsigned_abs(), N + 1);
            let (whole, part) = digits.split_at(digits.len() - N);
            let part = format!(".{part}");
            let part = part.trim_end_matches('0').trim_end_matches('.');
            let sign = if mass < 0 { "-" } else { "" };
            assert_eq!(text, format!("{sign}{whole}{part}"));
            assert_eq!(
                read::<_, decimal::Canon, N>(&text),
                Some((mass, &[][..])),
                "{text}"
            );
            assert_eq!(
                (Ok(value.to_f64()), Ok(value.to_f32())),
                (text.parse(), text.parse())
            );
            if let Ok(few) = i64::try_from(mass) {
                let few = data::Decimal::<i64, N>(few);
                assert_eq!((few.to_string(), few.to_f64()), (text, value.to_f64()));
            }
        }
    }
}

#[test]
fn writings() {
    let mut dice = common::Dice::default();
    written::<0>(&mut dice);
    written::<8>(&mut dice);
    written::<9>(&mut dice);
    written::<16>(&mut dice);
    written::<17>(&mut dice);
    written::<22>(&mut dice);
    written::<23>(&mut dice);
    written::<38>(&mut dice);
}

/// just below, on and above the middle of two floats, of 32 bits too, where one rounding after the other goes wrong
#[test]
fn halves() {
    let mut dice = common::Dice::default();
    for _ in 0..10_000 {
        let odd = (1 << 53) | (dice.word() >> 11) | 1;
        let middle = u128::from(odd) * 10u128.pow(22);
        for mass in [
            middle - 1,
            middle,
            middle + 1 + u128::from(dice.word() >> 12),
        ] {
            let value = data::Decimal::<u128, 22>(mass);
            assert_eq!(Ok(value.to_f64()), value.to_string().parse(), "{value}");
        }
        let low = f32::from_bits(0x3800_0000 + dice.word() as u32 % 0x2700_0000);
        let middle = f64::midpoint(low.into(), low.next_up().into());
        let text = format!("{middle:.38}");
        let mass = read::<i128, decimal::Liberal, 38>(&text).map(|(mass, _)| mass);
        for mass in mass.into_iter().flat_map(|mass| [mass - 1, mass]) {
            let value = data::Decimal::<i128, 38>(mass);
            assert_eq!(Ok(value.to_f32()), value.to_string().parse(), "{value}");
        }
        let near = (middle * 1e8) as i64;
        for mass in near.saturating_sub(2)..=near.saturating_add(2) {
            let value = data::Decimal::<i64, 8>(mass);
            assert_eq!(Ok(value.to_f32()), value.to_string().parse(), "{value}");
        }
    }
}
