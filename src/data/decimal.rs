use crate::{
    data::bytes::scan,
    proof::{decimal, width},
};
use std::fmt;

type Digit = scan::Class<{ scan::DIGIT }, true>;

/// a number in units of its `N`th place behind the point
///
/// ```
/// use o3::{data::Decimal, proof::decimal::Liberal};
///
/// let (price, rest) = Decimal::<i64, 2>::lead::<Liberal>(b"12.50 EUR").expect("a price");
/// assert_eq!((price, rest), (Decimal(1250), &b" EUR"[..]));
/// assert_eq!(price.to_string(), "12.5");
/// ```
///
/// 38 places at most
///
/// ```compile_fail,E0080
/// use o3::data::Decimal;
///
/// let _ = Decimal::<u128, 39>(1).to_string();
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Decimal<T, const N: usize>(pub T);

impl<T: width::Bitwidth, const N: usize> Decimal<T, N> {
    pub(crate) const PLACES: u32 = {
        assert!(N < 39, "more places than a number has digits");
        N as u32
    };
    const UNIT: u128 = 10u128.pow(Self::PLACES);

    #[inline(always)]
    pub fn lead<C: decimal::Spell>(input: &[u8]) -> Option<(Self, &[u8])> {
        use crate::proof::decimal::Figures;
        let (minus, digits) = split::<T>(input);
        let (whole, rest) = Figures::read(0, digits);
        let count = digits.len() - rest.len();
        if N > Figures::MOST
            || !matches!(count, 1..=Figures::MOST)
            || matches!(digits, [b'0', b'0'..=b'9', ..])
        {
            return Self::far::<C>(minus, digits);
        }
        let whole = u128::from(whole) * Self::UNIT;
        let (units, rest) = match rest {
            [b'.', tail @ ..] => {
                let (part, rest) = Figures::read(0, tail);
                let places = tail.len() - rest.len();
                let part = if (1..=N).contains(&places) {
                    part * Figures::TENS[N - places]
                } else if (N + 1..=Figures::MOST).contains(&places)
                    && part.is_multiple_of(Figures::TENS[places - N])
                {
                    part / Figures::TENS[places - N]
                } else {
                    return Self::far::<C>(minus, digits);
                };
                (whole + u128::from(part), rest)
            }
            _ => (whole, rest),
        };
        if matches!(rest, [b'e' | b'E', ..]) || !C::NEGATES && minus && units == 0 {
            return Self::far::<C>(minus, digits);
        }
        Some((Self(decimal::join(sign(minus), units)?), rest))
    }

    #[cold]
    #[inline(never)]
    fn far<C: decimal::Spell>(minus: bool, digits: &[u8]) -> Option<(Self, &[u8])> {
        let (whole, rest) = Digit::cut(digits);
        let (part, rest) = match rest {
            [b'.', tail @ ..] => match Digit::cut(tail) {
                ([], _) if !C::PADS || whole.is_empty() => return None,
                parts => parts,
            },
            _ if whole.is_empty() => return None,
            _ => (&whole[..0], rest),
        };
        if !C::PADS && matches!(whole, [] | [b'0', _, ..]) {
            return None;
        }
        let (power, rest) = match rest {
            [b'e' | b'E', tail @ ..] => power(tail)?,
            _ => (0, rest),
        };
        let places = power + i64::from(Self::PLACES) - part.len() as i64;
        let count = (whole.len() + part.len()) as i64 + places.min(0);
        let mut units = 0u128;
        for (at, digit) in whole.iter().chain(part).enumerate() {
            let digit = u128::from(digit - b'0');
            if (at as i64) < count {
                units = units.checked_mul(10)?.checked_add(digit)?;
            } else if digit != 0 {
                return None;
            }
        }
        if units != 0 && places > 0 {
            let unit = 10u128.checked_pow(places.try_into().ok()?)?;
            units = units.checked_mul(unit)?;
        } else if !C::NEGATES && minus && units == 0 {
            return None;
        }
        Some((Self(decimal::join(sign(minus), units)?), rest))
    }

    pub fn to_f64(&self) -> f64 {
        let (sign, mass) = decimal::parts(self.0);
        let value = if N <= 22 && mass < 1 << 53 {
            mass as i64 as f64 / const { Self::UNIT as f64 }
        } else {
            let (bits, power) = Self::near(mass);
            halved(bits as f64, power)
        };
        match sign {
            decimal::Polarity::Additive => value,
            decimal::Polarity::Subtract => -value,
        }
    }

    pub fn to_f32(&self) -> f32 {
        let value = self.to_f64();
        if value.to_bits() << 35 != 1 << 63 {
            return value as f32;
        }
        let (bits, power) = Self::near(decimal::parts(self.0).1);
        (halved(f64::from(bits as f32), power) as f32).copysign(value as f32)
    }

    #[cold]
    #[inline(never)]
    fn near(mass: u128) -> (u128, u32) {
        const MORE: u32 = 39;
        let five = const { 5u128.pow(Self::PLACES) };
        let blank = mass.leading_zeros() % 128;
        let top = mass << blank;
        let (bits, rest) = (top / five, top % five);
        let power = blank + Self::PLACES;
        if N <= 22 {
            return (bits | u128::from(rest != 0), power);
        }
        let top = rest << MORE;
        let more = (top / five) | u128::from(!top.is_multiple_of(five));
        (bits << MORE | more, power + MORE)
    }
}

impl<T: width::Bitwidth, const N: usize> fmt::Display for Decimal<T, N> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::data::bytes::{
            scan::{Ascii, PRINT},
            write::Spill,
        };
        let mut room = [0; 64];
        let mut text = Spill::new(&mut room);
        text.run(*self);
        out.write_str(Ascii::<PRINT>::cut(text.live()).0.as_str())
    }
}

fn sign(minus: bool) -> decimal::Polarity {
    if minus {
        decimal::Polarity::Subtract
    } else {
        decimal::Polarity::Additive
    }
}

#[inline(always)]
fn split<T: width::Bitwidth>(input: &[u8]) -> (bool, &[u8]) {
    match input {
        [b'-', digits @ ..] if T::MINUS != 0 => (true, digits),
        digits => (false, digits),
    }
}

fn power(text: &[u8]) -> Option<(i64, &[u8])> {
    let (minus, digits) = match text {
        [b'-', digits @ ..] => (true, digits),
        [b'+', digits @ ..] | digits => (false, digits),
    };
    let (digits, rest) = Digit::cut(digits);
    let power = digits.iter().fold(0i32, |power, digit| {
        let digit = i32::from(digit - b'0');
        power.saturating_mul(10).saturating_add(digit)
    });
    let power = i64::from(if minus { -power } else { power });
    (!digits.is_empty()).then_some((power, rest))
}

fn halved(value: f64, times: u32) -> f64 {
    value * f64::from_bits(u64::from(1023 - times) << 52)
}
