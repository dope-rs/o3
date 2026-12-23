use crate::proof::{
    decimal::{self, Numeral as _},
    outcome,
    range::{self, sealed::domain},
    width::{self, Tallying as _},
};
use std::{fmt, marker, num};

/// a number of the range `C`, which its number type holds whole
///
/// ```compile_fail,E0080
/// use o3::proof::range::{Between, Fitted};
///
/// let _ = Fitted::<u8, Between<0, 1000>>::fixed::<5>();
/// ```
#[derive(Debug, PartialEq, Eq, Ord, PartialOrd, Hash)]
pub struct Fitted<W, C> {
    pub(super) value: W,
    pub(super) _clause: marker::PhantomData<C>,
}

impl<W: Copy, C> Copy for Fitted<W, C> {}
impl<W: Copy, C> Clone for Fitted<W, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W, C> Fitted<W, C> {
    /// `value` lies in the range `C`
    pub(crate) const unsafe fn assume(value: W) -> Self {
        Self {
            value,
            _clause: marker::PhantomData,
        }
    }
}

impl<W: width::Bitwidth<Naked: domain::Domain>> From<W>
    for Fitted<W, <W::Naked as domain::Domain>::Limit>
{
    fn from(value: W) -> Self {
        const { assert!(W::MOST == Self::LAST) }
        Self {
            value,
            _clause: marker::PhantomData,
        }
    }
}

fn number<W: width::Bitwidth>(word: W) -> u64 {
    word.into().bits().widen() as u64
}

fn natural<W: width::Bitwidth, C: range::Clause, I: width::Bitwidth, H>(
    input: I,
) -> Result<u128, outcome::Diverge<I, H>> {
    let raw: I::Naked = input.into();
    match raw.try_into() {
        Ok(n) if n >= Fitted::<W, C>::FIRST => Ok(n),
        _ => Err(outcome::Diverge::Lesser(input)),
    }
}

impl<W: width::Bitwidth, C> Fitted<W, C> {
    /// `n` lies in the range `C` and is a value of `W`
    unsafe fn issue(n: u64) -> Self {
        const {
            assert!(size_of::<W::Naked>() == size_of::<W>());
            assert!(align_of::<W::Naked>() == align_of::<W>());
        }
        let naked = W::Naked::integer(W::Mass::low(u128::from(n)));
        // SAFETY: the caller has a number of this range, no other is left out by `W`
        unsafe {
            use std::ptr::from_ref;
            Self::assume(from_ref(&naked).cast::<W>().read())
        }
    }
}

impl<W: width::Bitwidth, C: range::Clause> Fitted<W, C> {
    const ORIGIN: W::Mass = <W::Mass as width::Given<0>>::GIVEN;
    const FIRST: u128 = if W::LEAST > C::LOW as u128 {
        W::LEAST
    } else {
        C::LOW as u128
    };
    const LAST: u128 = {
        assert!(C::HIGH as u128 <= W::MOST, "a range wider than its number");
        C::HIGH as u128
    };

    pub const fn get(self) -> W {
        self.value
    }

    pub fn try_new<I: width::Bitwidth>(input: I) -> Result<Self, outcome::Diverge<I, I>> {
        let n = natural::<W, C, _, _>(input)?;
        if n > Self::LAST {
            return Err(outcome::Diverge::Above(input));
        }
        // SAFETY: neither below the first nor above the last number
        Ok(unsafe { Self::issue(n as u64) })
    }

    pub const fn fixed<const N: u64>() -> Self
    where
        W: width::Given<N>,
    {
        const {
            assert!(N >= C::LOW && N as u128 <= Self::LAST);
            Self {
                value: W::GIVEN,
                _clause: marker::PhantomData,
            }
        }
    }

    pub fn fit<V: width::Bitwidth, D: range::Clause>(self) -> Fitted<V, D> {
        const {
            assert!(Self::FIRST >= Fitted::<V, D>::FIRST && Self::LAST <= Fitted::<V, D>::LAST);
        }
        // SAFETY: the other range holds all of this one
        unsafe { Fitted::issue(number(self.value)) }
    }

    pub fn amount<V: width::Bitwidth, I: width::Bitwidth>(
        self,
        need: I,
    ) -> Result<Fitted<V, C>, outcome::Diverge<I, outcome::Dearth<I, Self>>> {
        const { assert!(Self::LAST <= Fitted::<V, C>::LAST) }
        let n = natural::<V, C, _, _>(need)?;
        if n > u128::from(number(self.value)) {
            return Err(outcome::Diverge::Above(outcome::Dearth {
                need,
                spare: self,
            }));
        }
        // SAFETY: neither below the first nor above a number of the range
        Ok(unsafe { Fitted::issue(n as u64) })
    }
}

impl<W: width::Bitwidth<Mass = W>, C: range::Clause> Fitted<W, C> {
    pub const ZERO: Self = {
        assert!(C::LOW == 0 && Self::LAST <= W::MOST);
        Self {
            value: Self::ORIGIN,
            _clause: marker::PhantomData,
        }
    };

    pub(crate) fn last(self) -> Result<Fitted<W::Ordinate, C>, outcome::Dry> {
        let Ok(value) = W::Ordinate::try_from(self.value.into()) else {
            return Err(outcome::Dry);
        };
        Ok(Fitted {
            value,
            _clause: marker::PhantomData,
        })
    }

    pub fn next(self) -> Result<Fitted<W::Ordinate, C>, outcome::Crowded<Self>> {
        let n = number(self.value);
        if n == Self::LAST as u64 {
            return Err(outcome::Crowded { cap: self });
        }
        // SAFETY: one above a number that is not the last
        Ok(unsafe { Fitted::issue(n + 1) })
    }

    pub fn walk(self) -> impl DoubleEndedIterator<Item = Fitted<W::Ordinate, C>> {
        const { assert!(C::LOW <= 1) }
        // SAFETY: from one to a number of the range
        (1..=number(self.value)).map(|n| unsafe { Fitted::issue(n) })
    }
}

impl<C: range::Clause> Fitted<usize, C> {
    pub const FULL: Self = {
        assert!(C::LOW == 0 && C::HIGH <= usize::MAX as u64);
        Self {
            value: C::HIGH as usize,
            _clause: marker::PhantomData,
        }
    };

    pub const fn try_from(need: usize) -> Result<Self, outcome::Dearth<usize, usize>> {
        const { assert!(C::LOW == 0) }
        let spare = Self::LAST as usize;
        if need > spare {
            return Err(outcome::Dearth { need, spare });
        }
        Ok(Self {
            value: need,
            _clause: marker::PhantomData,
        })
    }

    /// `need` more than this, if the range goes so far
    pub(crate) const fn admit(self, need: usize) -> Result<Self, outcome::Dearth<usize, usize>> {
        let spare = Self::LAST as usize - self.value;
        if need > spare {
            return Err(outcome::Dearth { need, spare });
        }
        Ok(Self {
            value: self.value + need,
            ..self
        })
    }
}

impl<W: width::Bitwidth<Ordinate = W>, C: range::Clause> Fitted<W, C> {
    pub fn prior(self) -> Fitted<usize, C> {
        const { assert!(C::LOW == 0) }
        let mut index = self.fit::<usize, C>();
        index.value -= 1;
        index
    }
}

impl<W: fmt::Display, C> fmt::Display for Fitted<W, C> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(out)
    }
}

impl<W: PartialEq, C> PartialEq<W> for Fitted<W, C> {
    fn eq(&self, other: &W) -> bool {
        self.value == *other
    }
}

fn log(mass: u64) -> u32 {
    use crate::proof::decimal::Figures;
    let near = ((u64::BITS - mass.leading_zeros()) * 1233) >> 12;
    near - u32::from(mass < Figures::TENS[near as usize])
}

impl<T: width::Bitwidth> Fitted<num::NonZeroU8, decimal::Printer<T>> {
    pub(in crate::proof) fn digits(value: T) -> Self {
        use crate::proof::decimal::{Polarity, parts};
        let (sign, mass) = parts(value);
        let log = if T::MOST <= u64::MAX as u128 {
            log(mass as u64 | 1)
        } else {
            (mass | 1).ilog10()
        };
        let letters = 1 + u64::from(log) + u64::from(sign == Polarity::Subtract);
        // SAFETY: as many letters as this number has, and none has more than `T` allows
        unsafe { Self::issue(letters) }
    }
}
