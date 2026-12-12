use pool::state;

use crate::buffer::{
    pool,
    pool::owners,
    write::{Sink, consume::Error},
};

/// A target and its admitted end position.
pub struct Limit<T, B> {
    target: T,
    end: u32,
    brand: B,
}

impl<T: AsRef<[u8]>, B> AsRef<[u8]> for Limit<T, B> {
    fn as_ref(&self) -> &[u8] {
        self.target.as_ref()
    }
}

impl<T, B> Limit<T, B> {
    pub fn into_parts(self) -> (T, B) {
        (self.target, self.brand)
    }
}

impl<'pool, L, B> Limit<&'pool pool::Pool<state::Uninit, owners::Plain<L>>, B>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub const fn remaining(&self) -> usize {
        self.end as usize
    }

    pub fn try_bind(
        target: &'pool pool::Pool<state::Uninit, owners::Plain<L>>,
        bytes: usize,
        brand: B,
    ) -> Result<Self, (B, Error)> {
        if let Err(error) = Error::check(bytes, target.capacity().get() as usize) {
            return Err((brand, error));
        }
        Ok(Self {
            target,
            end: bytes as u32,
            brand,
        })
    }

    pub fn acquire(&self) -> Option<Limit<pool::Span<owners::Plain<L>>, B>>
    where
        B: Copy,
    {
        let Self { target, end, brand } = *self;
        Some(Limit {
            target: target.acquire()?,
            end,
            brand,
        })
    }
}

impl<L, M, B> Limit<pool::Span<owners::Plain<L>, M>, B>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub const fn remaining(&self) -> usize {
        self.end as usize - self.target.len()
    }

    fn try_admit<I: owners::Known>(
        &mut self,
        input: I,
    ) -> Result<pool::Append<'_, I, L, M>, Error> {
        Error::check(input.len(), self.remaining())?;
        Ok(pool::Append {
            target: &mut self.target,
            input,
        })
    }
}

impl<L, M, B> Sink for Limit<pool::Span<owners::Plain<L>, M>, B>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    type Error = Error;

    fn write_slice(&mut self, src: &[u8]) -> Result<(), Error> {
        self.try_admit(src)?.commit();
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Error> {
        let input = owners::Measured::try_slices(slices, usize::MAX)?;
        self.try_admit(input)?.commit();
        Ok(())
    }

    fn write_framed<const P: usize, const S: usize>(
        &mut self,
        prefix: &[u8; P],
        body: &[u8],
        suffix: &[u8; S],
    ) -> Result<(), Error> {
        self.try_admit(owners::Measured::framed(prefix, body, suffix))?
            .commit();
        Ok(())
    }
}

impl<L, B> Limit<pool::Span<owners::Plain<L>>, B>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    pub fn try_from(
        target: pool::Span<owners::Plain<L>>,
        bytes: usize,
        brand: B,
    ) -> Result<Self, (pool::Span<owners::Plain<L>>, B, Error)> {
        let start = target.len();
        if let Err(error) = Error::check(bytes, target.capacity().get() as usize - start) {
            return Err((target, brand, error));
        }
        Ok(Self {
            target,
            end: (start + bytes) as u32,
            brand,
        })
    }
}

const _: () = {
    assert!(size_of::<Limit<pool::Span, u8>>() == size_of::<pool::Span>() + size_of::<usize>());
    assert!(size_of::<Option<Limit<pool::Span, u8>>>() == size_of::<Limit<pool::Span, u8>>());
};
