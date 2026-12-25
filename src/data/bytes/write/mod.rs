use crate::{
    data,
    proof::{decimal, width},
    store,
};
use std::convert;

mod block;
mod jury;
mod lead;
mod sealed;
pub mod swap;
mod tells;
mod told;
mod unread;
pub use block::Block;
pub use jury::Jury;
pub use lead::Lead;
pub use sealed::{
    fixed::Fixed, packer::Packer, prefix::Prefix, scribe::Scribe, spill::Spill, window::Window,
};
pub use tells::Tells;
pub use told::Told;
pub use unread::Unread;

static FLAGS: [Fixed<16>; 2] = [Fixed::new(b"false"), Fixed::new(b"true")];

/// a run of bytes that is written in one go, the same ones each time; a `String` takes only text
///
/// ```compile_fail,E0080
/// use o3::data::bytes::write::Scribe as _;
///
/// let _ = String::new().put(("text", [0xff]));
/// ```
pub trait Phrase {
    const TEXT: store::Utf8;
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error>;

    #[inline(always)]
    fn size(&self) -> usize {
        use crate::data::bytes::write::sealed::pens::count::Count;
        Count::<false>::of(self)
    }

    /// the room that a pen asks for before it writes this; a text whose bytes go as words may ask once more
    fn most(&self) -> usize {
        use crate::data::bytes::write::sealed::pens::most::Most;
        Most::of(self).sum()
    }
}

/// the pen that a [`Phrase`] writes with
pub trait Stream: Sized {
    type Error;
    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error>;

    fn number<T: width::Bitwidth>(
        &mut self,
        value: &decimal::Printer<T>,
    ) -> Result<(), Self::Error> {
        use crate::store::vector::{Borne, Copied};
        const MOST: usize = decimal::Printer::<i128>::LIMIT;
        self.append(Borne::<u8, u8, MOST, Copied>::from(value).as_ref())
    }

    #[inline(always)]
    fn prefix(&mut self, text: Prefix<'_>) -> Result<(), Self::Error> {
        self.append(text.as_bytes())
    }

    #[inline(always)]
    fn block<const N: usize>(&mut self, text: Block<'_, N>) -> Result<(), Self::Error> {
        self.prefix(text.into())
    }

    fn real(&mut self, value: decimal::Real) -> Result<(), Self::Error> {
        let mut window = [0; 48];
        let mut text = Spill::new(&mut window);
        text.run(value);
        self.append(text.live())
    }

    #[inline(always)]
    fn flag(&mut self, value: bool) -> Result<(), Self::Error> {
        self.fixed(&FLAGS[usize::from(value)])
    }

    #[inline(always)]
    fn fixed<const N: usize>(&mut self, text: &'static Fixed<N>) -> Result<(), Self::Error> {
        self.append(text.as_bytes())
    }

    #[inline(always)]
    fn lead<const N: usize>(&mut self, lead: &'static Lead<N>) -> Result<(), Self::Error> {
        self.fixed(&lead.text)
    }

    fn swap<const SET: u128>(&mut self, text: swap::Spelled<'_, SET>) -> Result<(), Self::Error> {
        text.walk(self)
    }

    fn unread<const SET: u128>(
        &mut self,
        Unread { text, jury }: Unread<'_>,
        table: &swap::Table<SET>,
    ) -> Result<(), Self::Error> {
        self.swap(swap::Spelled(jury.judge(text.bytes()), table))
    }
}

impl Stream for Vec<u8> {
    type Error = convert::Infallible;

    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.extend_from_slice(source);
        Ok(())
    }
}

/// a struct that lends its fields to who writes it out
pub trait Record {
    type Shape;
    type Fields;

    fn fields(self) -> Self::Fields;
}

/// rows that are lent one after the other
pub trait Records {
    type Row<'r>;
    type Error;
    type Walk<'a>
    where
        Self: 'a;

    fn walk(&self) -> Self::Walk<'_>;
    /// so many at least, known without a walk
    fn least(&self) -> usize;
    fn next<'r>(walk: &'r mut Self::Walk<'_>) -> Option<Result<Self::Row<'r>, Self::Error>>;
}

impl<T: store::Steady> Phrase for T {
    const TEXT: store::Utf8 = T::TEXT;

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.append(self.as_ref())
    }
}

impl<P: Phrase, const N: usize> Phrase for [P; N] {
    const TEXT: store::Utf8 = P::TEXT;

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        for part in self {
            part.stream(out)?;
        }
        Ok(())
    }
}

impl<T: width::Bitwidth> Phrase for &decimal::Printer<T> {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.number(self)
    }
}

impl<T: width::Bitwidth> Phrase for decimal::Printer<T> {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.number(self)
    }
}

impl Phrase for bool {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.flag(*self)
    }
}

impl Phrase for decimal::Real {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.real(*self)
    }
}

impl<T: width::Bitwidth, const N: usize> Phrase for data::Decimal<T, N> {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        use crate::proof::decimal::{Polarity, parts};
        let (sign, mass) = parts(self.0);
        if sign == Polarity::Subtract {
            out.append(b"-")?;
        }
        match u64::try_from(mass) {
            Ok(mass) if Self::PLACES <= 16 => short::<W, N>(out, mass),
            _ => long::<W, N>(out, mass),
        }
    }
}

#[inline(always)]
fn short<W: Stream, const N: usize>(out: &mut W, mass: u64) -> Result<(), W::Error> {
    let unit = const { 10u64.pow(if N <= 16 { N as u32 } else { 0 }) };
    let part = mass % unit;
    out.number(&decimal::Printer::new(mass / unit))?;
    if part != 0 {
        use crate::data::bytes::write::sealed::digits::places;
        let (text, count) = places::<N>(part);
        out.append(b".")?;
        out.prefix(Prefix::new(&text, count))?;
    }
    Ok(())
}

#[inline(never)]
fn long<W: Stream, const N: usize>(out: &mut W, mass: u128) -> Result<(), W::Error> {
    let mut digits = [0; decimal::Printer::<u128>::LIMIT];
    decimal::Printer::new(mass).padded(&mut digits);
    let (mut whole, mut part) = digits.split_at(digits.len() - N);
    while let [b'0', rest @ ..] = whole
        && !rest.is_empty()
    {
        whole = rest;
    }
    while let [rest @ .., b'0'] = part {
        part = rest;
    }
    out.append(whole)?;
    if !part.is_empty() {
        out.append(b".")?;
        out.append(part)?;
    }
    Ok(())
}

impl<L: Phrase, R: Phrase> Phrase for (L, R) {
    const TEXT: store::Utf8 = store::Utf8(L::TEXT.0 && R::TEXT.0);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        self.0.stream(out)?;
        self.1.stream(out)
    }
}

impl<P: Phrase> Phrase for Option<P> {
    const TEXT: store::Utf8 = P::TEXT;

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        match self {
            Some(part) => part.stream(out),
            None => Ok(()),
        }
    }
}

impl<const N: usize> Phrase for &[&[u8]; N] {
    const TEXT: store::Utf8 = store::Utf8(false);

    #[inline(always)]
    fn stream<W: Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        for part in *self {
            out.append(part)?;
        }
        Ok(())
    }
}
