use o3::{
    data,
    proof::{decimal, width},
};
use std::fmt;

pub mod common;

fn read<T: width::Bitwidth, C: decimal::Spell, const N: usize>(text: &str) -> Option<(T, &str)> {
    let (value, rest) = data::Decimal::<T, N>::lead::<C>(text.as_bytes())?;
    Some((value.0, &text[text.len() - rest.len()..]))
}

#[test]
fn money() {
    type Price = data::Decimal<i64, 2>;
    let read = Price::lead::<decimal::Liberal>;
    let (price, rest) = read(b"12.50 EUR").expect("a price");
    assert_eq!((price, rest), (data::Decimal(1250), &b" EUR"[..]));
    assert_eq!(price.to_string(), "12.5");
    assert_eq!(read(b"12.505"), None);
    assert!(price < data::Decimal(1251));
}

#[test]
fn texts() {
    use std::num::NonZeroU64;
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
    assert_eq!(read::<NonZeroU64, decimal::Liberal, 2>("0.00"), None);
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
