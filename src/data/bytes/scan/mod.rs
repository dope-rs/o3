use crate::proof::outcome;

mod sealed;
pub use sealed::{
    ahead::Ahead,
    ascii::Ascii,
    classes::Class,
    hits::Hit,
    stops::{Fence, Stop, Stops},
};

pub const ALL: u128 = u128::MAX;
pub const UPPER: u128 = ((1 << 26) - 1) << b'A';
const LOWER: u128 = UPPER << 32;
pub const ALPHA: u128 = LOWER | UPPER;
pub const DIGIT: u128 = ((1 << 10) - 1) << b'0';
pub const ALNUM: u128 = ALPHA | DIGIT;
pub const HOST: u128 = ALNUM | 1 << b'-' | 1 << b'.' | 1 << b'_';
pub const PRINT: u128 = (ALL >> 1) & !(u32::MAX as u128);
const QUOTED: u128 = !(1 << b'"' | 1 << b'\\');
pub const CLEAN: u128 = QUOTED & !(u32::MAX as u128);

#[inline]
pub(in crate::data::bytes) fn check(text: &[u8]) -> Result<(), std::str::Utf8Error> {
    if is_utf8(text) { Ok(()) } else { refuse(text) }
}

pub(in crate::data::bytes) fn is_utf8(text: &[u8]) -> bool {
    use crate::data::bytes::scan::sealed::{texts::plain, utf8::is_mixed};
    let rest = plain(text);
    rest.is_empty() || is_mixed(rest)
}

#[cold]
fn refuse(text: &[u8]) -> Result<(), std::str::Utf8Error> {
    use std::str::from_utf8;
    from_utf8(text).map(drop)
}

static NIBBLES: [u8; 256] = {
    let mut nibbles = [u8::MAX; 256];
    let mut nibble = 0;
    while nibble < 16 {
        use crate::proof::decimal::Printer;
        let [_, digit] = Printer::hex(nibble);
        nibbles[digit as usize] = nibble;
        nibbles[digit.to_ascii_uppercase() as usize] = nibble;
        nibble += 1;
    }
    nibbles
};

/// the value of a hexadecimal digit, small or capital
#[derive(Debug, Eq, PartialEq)]
pub struct Hex(u8);

impl Hex {
    pub const fn parse(byte: u8) -> Result<Self, outcome::Errant<u8>> {
        match NIBBLES[byte as usize] {
            nibble @ ..16 => Ok(Self(nibble)),
            _ => Err(outcome::Errant(byte)),
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    /// the byte of two digits
    pub const fn pair(digits: [u8; 2]) -> Result<u8, outcome::Errant<[u8; 2]>> {
        match [NIBBLES[digits[0] as usize], NIBBLES[digits[1] as usize]] {
            [high @ ..16, low @ ..16] => Ok(high << 4 | low),
            _ => Err(outcome::Errant(digits)),
        }
    }

    #[inline(always)]
    pub(super) fn word(digits: &[u8; 4]) -> Option<u16> {
        let [a, b, c, d] = digits.map(|digit| u16::from(NIBBLES[usize::from(digit)]));
        (a | b | c | d < 16).then_some(a << 12 | b << 8 | c << 4 | d)
    }
}

pub enum Equal<const FOLD: bool> {}

impl<const FOLD: bool> Equal<FOLD> {
    pub const fn compare(input: &[u8], other: &[u8]) -> Result<(), outcome::Dry> {
        let same = if FOLD {
            input.eq_ignore_ascii_case(other)
        } else {
            input.len() == other.len() && Equal::<false>::strip(input, other).is_ok()
        };
        if same { Ok(()) } else { Err(outcome::Dry) }
    }
}

impl Equal<false> {
    pub const fn strip<'a>(mut input: &'a [u8], mut key: &[u8]) -> Result<&'a [u8], outcome::Dry> {
        while let [want, rest @ ..] = key {
            match input {
                [byte, tail @ ..] if *byte == *want => input = tail,
                _ => return Err(outcome::Dry),
            }
            key = rest;
        }
        Ok(input)
    }
}

const _: () = {
    assert!(size_of::<Class<ALL, true>>() == 1);
    assert!(size_of::<Hex>() == 1);
};
