use crate::proof::{
    self, Primal as _,
    decimal::rules::{
        forms::{self, Cause as _, Enough as _, Negative as _, Tail as _},
        integers,
    },
    outcome, width,
    width::Tallying as _,
};
use std::{convert, fmt, marker};

mod figures;
mod glyph;
mod printer;
mod real;
mod rules;
mod sealed;
mod sigils;
mod taking;
pub use figures::Figures;
pub use glyph::Glyph;
pub use printer::Printer;
pub use real::Real;
pub(super) use rules::integers::{Numeral, Reject};
pub use sealed::number::Number;
pub use sigils::Sigils;
pub use taking::Taking;

/// no sign
#[derive(Clone, Copy, Debug)]
pub enum Signless {}
/// `+` or no sign
#[derive(Clone, Copy, Debug)]
pub enum Added {}
/// `-` or no sign
#[derive(Clone, Copy, Debug)]
pub enum Minus {}
/// `+`, `-` or no sign
#[derive(Clone, Copy, Debug)]
pub enum Signs {}
/// zeros in front and a minus before zero are fine
#[derive(Clone, Copy, Debug)]
pub enum Liberal {}
/// neither zeros in front nor a minus before zero
#[derive(Clone, Copy, Debug)]
pub enum Canon {}
/// no zeros in front
#[derive(Clone, Copy, Debug)]
pub enum Minimal {}
/// the whole text is the number
#[derive(Clone, Copy, Debug)]
pub enum Entire {}
/// the digits in front are the number, the rest comes back
#[derive(Clone, Copy, Debug)]
pub enum Prelude {}
/// exactly `N` digits
#[derive(Clone, Copy, Debug)]
pub enum Precise<const N: usize> {}
/// `N` digits at most, the missing ones are zeros
#[derive(Clone, Copy, Debug)]
pub enum Scales<const N: usize> {}
/// so few digits that the number always holds them
#[derive(Clone, Copy, Debug)]
pub enum Modest {}
/// digits that may be too many for the number
#[derive(Clone, Copy, Debug)]
pub enum Growing {}

impl proof::Decree for Signless {}
impl proof::Decree for Added {}
impl proof::Decree for Minus {}
impl proof::Decree for Signs {}
impl proof::Decree for Liberal {}
impl proof::Decree for Canon {}
impl proof::Decree for Minimal {}
impl proof::Decree for Entire {}
impl proof::Decree for Prelude {}
impl<const N: usize> proof::Decree for Precise<N> {}
impl<const N: usize> proof::Decree for Scales<N> {}
impl proof::Decree for Modest {}
impl proof::Decree for Growing {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Polarity {
    Additive,
    Subtract,
}

impl proof::Primal for Polarity {
    const BLANK: Self = Self::Additive;
}

/// which spellings of a number are taken
pub trait Spell: proof::Decree {
    type Pad: Copy + fmt::Debug + forms::Cause;
    type Negate: Copy + fmt::Debug + forms::Cause;
    const PADS: bool = <Self::Pad as forms::Cause>::REJECT.is_ok();
    const NEGATES: bool = <Self::Negate as forms::Cause>::REJECT.is_ok();
}

impl Spell for Liberal {
    type Pad = convert::Infallible;
    type Negate = convert::Infallible;
}
impl Spell for Canon {
    type Pad = ();
    type Negate = ();
}
impl Spell for Minimal {
    type Pad = ();
    type Negate = convert::Infallible;
}

/// whether digits can be too many for their number
pub trait Risk: proof::Decree + Copy + fmt::Debug {
    type Exceed: Copy + fmt::Debug + forms::Cause;
    type Count: width::Tallying + width::Given<0> + fmt::Debug;
    const CEILING: usize;
}

impl Risk for Modest {
    type Exceed = convert::Infallible;
    type Count = u8;
    const CEILING: usize = 0;
}
impl Risk for Growing {
    type Exceed = ();
    type Count = usize;
    const CEILING: usize = usize::MAX;
}

/// how many letters were taken
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Locus<W>(W);

impl<W: width::Tallying> Locus<W> {
    pub fn get(&self) -> usize {
        self.0.widen() as usize
    }
}

/// why a letter was not taken
#[derive(Debug)]
pub enum Loss<C: Spell, G: Taking> {
    Octet(outcome::Errant<G::Misread>),
    Signage(u8),
    Padded(C::Pad),
    Larger(G::Longer),
    Surfeit(<G::Danger as Risk>::Exceed, Glyph),
}

/// why the letters taken are no number
#[derive(Debug)]
pub enum Absence<T: width::Bitwidth, S: Sigils, C: Spell, G: Taking> {
    Scarcity(G::Shortage, Locus<<G::Danger as Risk>::Count>),
    Bare(Result<S::Positum, S::Negated>),
    Vanish(<T::Failure as Reject>::Cause, outcome::Dry),
    Subzero(S::Negated, C::Negate),
}

/// where the reading stopped, and why
#[derive(Debug)]
pub struct At {
    pub offset: usize,
    pub sign: Polarity,
    pub cause: Loss<Liberal, Entire>,
}

#[derive(Debug)]
pub enum Error<T: width::Bitwidth, S: Sigils> {
    Read(At),
    End(Absence<T, S, Liberal, Entire>),
}

/// a number that is read piece by piece
#[derive(Clone, Copy, Debug)]
pub struct Parsing<T: width::Bitwidth, S: Sigils, C: Spell, G: Taking> {
    taken: Locus<<G::Danger as Risk>::Count>,
    value: T::Mass,
    sign: forms::Lead<S>,
    _rule: marker::PhantomData<(C, G)>,
}

impl<T: width::Bitwidth, S: Sigils, C: Spell, G: Taking> proof::Primal for Parsing<T, S, C, G> {
    const BLANK: Self = {
        assert!(G::MOST >= G::LEAST);
        assert!(G::MOST <= T::MOST.ilog10() as usize || G::MOST <= G::Danger::CEILING);

        Self {
            taken: Locus(<<G::Danger as Risk>::Count as width::Given<0>>::GIVEN),
            value: <T::Mass as width::Given<0>>::GIVEN,
            sign: forms::Lead::Plain,
            _rule: marker::PhantomData,
        }
    };
}

impl<T: width::Bitwidth, S: Sigils, C: Spell, G: Taking> Parsing<T, S, C, G> {
    fn digits(&self) -> usize {
        self.taken.get() - usize::from(!matches!(self.sign, forms::Lead::Plain))
    }

    pub fn sign(&self) -> Polarity {
        match self.sign {
            forms::Lead::Minus(_) => Polarity::Subtract,
            _ => Polarity::Additive,
        }
    }

    const fn most(&self) -> u128 {
        match self.sign {
            forms::Lead::Minus(_) => T::MINUS,
            _ => T::MOST,
        }
    }

    /// the number of so many digits behind its sign
    fn made(self, mass: u64, count: usize) -> Option<T> {
        let sign = self.sign();
        let is_odd = !C::NEGATES && mass == 0 && sign == Polarity::Subtract;
        if is_odd || !(1..=Figures::MOST).contains(&count) {
            return None;
        }
        join(sign, mass.into())
    }

    fn push(&mut self, glyph: Glyph) -> Result<(), Loss<C, G>> {
        let digits = self.digits();
        if let Err(long) = G::Longer::REJECT
            && digits == G::MOST
        {
            return Err(Loss::Larger(long));
        }
        if G::LEAST != 0
            && let Err(pad) = C::Pad::REJECT
            && digits != 0
            && self.value == <T::Mass as width::Given<0>>::GIVEN
        {
            return Err(Loss::Padded(pad));
        }
        let digit = u128::from(u8::from(glyph));
        let (next, carry) = self.value.widen().carrying_mul_add(10, digit, 0);
        if let Err(excess) = <G::Danger as Risk>::Exceed::REJECT
            && (carry != 0 || next > self.most())
        {
            return Err(Loss::Surfeit(excess, glyph));
        }
        self.value = T::Mass::low(next);
        self.taken.0 = <G::Danger as Risk>::Count::low(self.taken.get() as u128 + 1);
        Ok(())
    }

    pub fn read<'a>(&mut self, source: &'a [u8]) -> Result<G::Residue<'a>, Loss<C, G>> {
        let mut rest = source;
        while let [byte, tail @ ..] = rest {
            match Glyph::parse(*byte) {
                Ok(digit) => self.push(digit)?,
                Err(outcome::Errant(mark @ (b'+' | b'-'))) if self.taken.get() == 0 => {
                    let Some(sign) = forms::Lead::read::<T>(mark) else {
                        return Err(Loss::Signage(mark));
                    };
                    self.sign = sign;
                    self.taken.0 = <G::Danger as Risk>::Count::low(1);
                }
                Err(outcome::Errant(bad)) => {
                    return match G::Misread::stop(bad, rest) {
                        Ok(tail) => Ok(tail),
                        Err(octet) => Err(Loss::Octet(outcome::Errant(octet))),
                    };
                }
            }
            rest = tail;
        }
        Ok(G::Misread::END)
    }

    pub fn split(&self) -> (Locus<<G::Danger as Risk>::Count>, T::Mass, S::Signum) {
        let sign = match self.sign {
            forms::Lead::Minus(mark) => S::Signum::negative(mark),
            _ => S::Signum::BLANK,
        };
        (self.taken, self.value, sign)
    }

    pub fn finish(self) -> Result<T, Absence<T, S, C, G>> {
        let digits = self.digits();
        if G::LEAST == 0 && digits == 0 {
            match self.sign {
                forms::Lead::Plus(mark) => return Err(Absence::Bare(Ok(mark))),
                forms::Lead::Minus(mark) => return Err(Absence::Bare(Err(mark))),
                forms::Lead::Plain => {}
            }
        }
        let value = match G::Shortage::complete(self.value, digits, G::MOST) {
            Ok(value) => value,
            Err(missing) => return Err(Absence::Scarcity(missing, self.taken)),
        };
        if let forms::Lead::Minus(mark) = self.sign
            && let Err(negate) = C::Negate::REJECT
            && self.value == <T::Mass as width::Given<0>>::GIVEN
        {
            return Err(Absence::Subzero(mark, negate));
        }
        let bits = integers::signed(value, self.sign());
        match T::try_from(T::Naked::integer(bits)) {
            Ok(n) => Ok(n),
            Err(error) => {
                let (cause, zero) = error.reject();
                Err(Absence::Vanish(cause, zero))
            }
        }
    }
}

impl<T: width::Bitwidth, S: Sigils> Parsing<T, S, Liberal, Entire> {
    #[inline]
    pub fn parse(input: impl AsRef<[u8]>) -> Result<T, Error<T, S>> {
        let input = input.as_ref();
        let (mass, count) = Figures::front(input);
        if count == input.len()
            && count != 0
            && let Some(number) = join(Polarity::Additive, mass.into())
        {
            return Ok(number);
        }
        Self::whole(input)
    }

    fn whole(input: &[u8]) -> Result<T, Error<T, S>> {
        let read = match Parsing::<T, S, Liberal, Prelude>::signed(input) {
            None => Parsing::<T, S, Liberal, Prelude>::BLANK.few(input),
            read => read,
        };
        if let Some((number, [])) = read {
            return Ok(number);
        }
        let mut number = Self::BLANK;
        if let Err(cause) = number.read(input) {
            return Err(Error::Read(At {
                offset: number.taken.get(),
                sign: number.sign(),
                cause,
            }));
        }
        number.finish().map_err(Error::End)
    }
}

impl<T: width::Bitwidth, S: Sigils, C: Spell> Parsing<T, S, C, Prelude> {
    #[inline(always)]
    pub fn lead(input: &[u8]) -> Option<(T, &[u8])> {
        match Self::BLANK.few(input) {
            None => far::<T, S, C>(input),
            number => number,
        }
    }

    #[inline(always)]
    pub fn word(letters: [u8; 8]) -> Option<(T, usize)> {
        let (mass, count) = Figures::word(letters);
        let is_odd = !C::PADS && count > 1 && letters[0] == b'0';
        if is_odd || count == 8 {
            return None;
        }
        Some((Self::BLANK.made(mass, count)?, count))
    }

    #[inline(always)]
    fn few(self, digits: &[u8]) -> Option<(T, &[u8])> {
        if !C::PADS && matches!(digits, [b'0', b'0'..=b'9', ..]) {
            return None;
        }
        let (mass, rest) = Figures::read(0, digits);
        Some((self.made(mass, digits.len() - rest.len())?, rest))
    }

    fn signed(input: &[u8]) -> Option<(T, &[u8])> {
        let (byte, digits) = input.split_first()?;
        let number = Self {
            sign: forms::Lead::read::<T>(*byte)?,
            taken: Locus(width::Tallying::low(1)),
            ..Self::BLANK
        };
        number.few(digits)
    }
}

fn far<T: width::Bitwidth, S: Sigils, C: Spell>(input: &[u8]) -> Option<(T, &[u8])> {
    match Parsing::<T, S, C, Prelude>::signed(input) {
        None => {
            let mut number = Parsing::<T, S, C, Prelude>::BLANK;
            let rest = number.read(input).ok()?;
            Some((number.finish().ok()?, rest))
        }
        number => number,
    }
}

impl<T: width::Tallying, C: Spell, const N: usize> Parsing<T, Signless, C, Scales<N>> {
    pub fn fraction(&self) -> Result<T, outcome::Dry> {
        if self.taken.get() == 0 {
            return Err(outcome::Dry);
        }
        let Ok(value) = convert::Infallible::complete(self.value, self.digits(), N);
        Ok(value)
    }
}

/// a number below zero lies above every other one of its kind here
pub(crate) fn bits<T: width::Bitwidth>(value: T) -> u128 {
    value.into().bits().widen()
}

pub(crate) fn parts<T: width::Bitwidth>(value: T) -> (Polarity, u128) {
    let bits = value.into().bits();
    let sign = if bits.widen() > T::MOST {
        Polarity::Subtract
    } else {
        Polarity::Additive
    };
    (sign, integers::signed(bits, sign).widen())
}

pub(crate) fn join<T: width::Bitwidth>(sign: Polarity, mass: u128) -> Option<T> {
    let most = match sign {
        Polarity::Additive => T::MOST,
        Polarity::Subtract => T::MINUS,
    };
    if mass > most {
        return None;
    }
    let bits = integers::signed(T::Mass::low(mass), sign);
    T::try_from(T::Naked::integer(bits)).ok()
}

const _: () = {
    assert!(size_of::<Parsing<u16, Signless, Liberal, Scales<3>>>() == 4);
    assert!(size_of::<Parsing<u32, Signless, Liberal, Entire>>() == 16);
    assert!(size_of::<Glyph>() == 1);
};
