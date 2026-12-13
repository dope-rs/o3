use std::num::NonZero;

use crate::{
    base::{marker::ThreadBound, num::bounded},
    buffer::{storage::inline::Split, write},
};

/// One exclusive source with an admitted first byte, fixed window and trailing sample.
pub struct Window<'a, const NUMBER: usize, const SAMPLE: usize> {
    bytes: &'a mut [u8],
    at: NonZero<usize>,
    _thread: ThreadBound,
}

impl<'a, const NUMBER: usize, const SAMPLE: usize> Window<'a, NUMBER, SAMPLE> {
    pub(super) fn new(at: NonZero<usize>, bytes: &'a mut [u8]) -> Self {
        Self {
            bytes,
            at,
            _thread: ThreadBound::NEW,
        }
    }

    /// Admits the complete geometry before exposing any mutable part.
    pub fn try_at(bytes: &'a mut [u8], at: NonZero<usize>) -> Option<Self> {
        const { assert!(NUMBER <= usize::MAX - SAMPLE, "bounds") };
        if bytes.get(at.get()..)?.len() < NUMBER + SAMPLE {
            return None;
        }
        Some(Self::new(at, bytes))
    }

    /// Borrows disjoint parts while retaining the original source and extent.
    pub fn parts(&mut self) -> (&mut u8, &mut [u8; NUMBER], &[u8; SAMPLE]) {
        let source = self.bytes.as_mut_ptr();
        // SAFETY: admission retains the original exclusive slice. The nonzero
        // offset separates its first byte from the fixed window, and the sample
        // follows that window. All three returned borrows end with this loan.
        unsafe {
            (
                &mut *source,
                &mut *source.add(self.at.get()).cast::<[u8; NUMBER]>(),
                &*source.add(self.at.get() + NUMBER).cast::<[u8; SAMPLE]>(),
            )
        }
    }

    /// Narrows the mutable number to its encoded width, preserving the sample position.
    pub fn prefix<const MAX: u64>(
        &mut self,
        position: bounded::U64<0, MAX>,
    ) -> (&mut u8, &mut [u8], &[u8; SAMPLE]) {
        const { assert!((MAX as u128) < NUMBER as u128, "bounds") };
        let (first, number, sample) = self.parts();
        // SAFETY: the last position is strictly inside the fixed number.
        let number = unsafe { number.get_unchecked_mut(..=position.get() as usize) };
        (first, number, sample)
    }

    /// Splits after a retained position within the admitted fixed window.
    pub fn split<const MAX: u64>(
        self,
        position: bounded::U64<0, MAX>,
    ) -> (&'a mut [u8], &'a mut [u8]) {
        let split = Split::window(self, position);
        split.parts()
    }

    pub(in crate::buffer) fn into_parts(self) -> (&'a mut [u8], NonZero<usize>) {
        (self.bytes, self.at)
    }
}

/// An initialized packet prefix with a separate S-byte trailer.
pub struct Draft<O, const N: usize, const S: usize> {
    out: O,
    start: usize,
    at: NonZero<usize>,
    _thread: ThreadBound,
}

/// A packet with its trailer initialized, still owned by the caller.
pub struct Filled<F, const N: usize, const S: usize>(Draft<F, N, 0>);

/// The exact packet slice or a staged writer with a reserved trailer.
pub trait Output<const S: usize>: Backing<S, Self::Full> {
    type Full: Backing<0, Self::Full>;
}

pub trait Backing<const S: usize, F>: Sized {
    fn extent(&self) -> Option<usize>;
    fn prefix<const N: usize>(draft: &mut Draft<Self, N, S>) -> &mut [u8];
    fn fill<const N: usize>(draft: Draft<Self, N, S>, bytes: &[u8; S]) -> F;
}

impl<O: Output<S>, const N: usize, const S: usize> Draft<O, N, S> {
    /// Admits the initialized prefix, returning the unchanged writer on refusal.
    pub fn try_at(out: O, start: usize, at: NonZero<usize>) -> Result<Self, O> {
        if let Some(end) = out.extent()
            && start <= end
            && at.get() <= end - start
            && N <= end - start - at.get()
        {
            Ok(Self {
                out,
                start,
                at,
                _thread: ThreadBound::NEW,
            })
        } else {
            Err(out)
        }
    }

    pub fn split<const MAX: u64>(&mut self, position: bounded::U64<0, MAX>) -> (&[u8], &mut [u8]) {
        let window = Window::<N, 0>::new(self.at, O::prefix(self));
        let (prefix, suffix) = window.split(position);
        (prefix, suffix)
    }

    pub fn tail(self, bytes: &[u8; S]) -> Filled<O::Full, N, S> {
        Filled(Draft {
            start: self.start,
            at: self.at,
            out: O::fill(self, bytes),
            _thread: ThreadBound::NEW,
        })
    }
}

impl<F: Backing<0, F>, const N: usize, const S: usize> Filled<F, N, S> {
    pub fn window(&mut self) -> Window<'_, N, S> {
        Window::new(self.0.at, F::prefix(&mut self.0))
    }

    pub(super) fn into_parts(self) -> (F, usize) {
        (self.0.out, self.0.start)
    }

    pub fn into_inner(self) -> F {
        self.0.out
    }
}

impl<'a, const S: usize, T> Output<S> for write::raw::Spare<'a, S, T> {
    type Full = write::raw::Spare<'a, 0, T>;
}

impl<'a, const S: usize, T> Backing<S, write::raw::Spare<'a, 0, T>>
    for write::raw::Spare<'a, S, T>
{
    fn extent(&self) -> Option<usize> {
        Some(self.len())
    }

    fn prefix<const N: usize>(draft: &mut Draft<Self, N, S>) -> &mut [u8] {
        // SAFETY: admission bounded start by initialized progress, unchanged during the loan.
        unsafe { draft.out.as_mut_slice().get_unchecked_mut(draft.start..) }
    }

    fn fill<const N: usize>(
        draft: Draft<Self, N, S>,
        bytes: &[u8; S],
    ) -> write::raw::Spare<'a, 0, T> {
        draft.out.tail(bytes)
    }
}

impl<const S: usize> Output<S> for &mut [u8] {
    type Full = Self;
}

impl<'a, const S: usize> Backing<S, &'a mut [u8]> for &'a mut [u8] {
    fn extent(&self) -> Option<usize> {
        self.len().checked_sub(S)
    }

    fn prefix<const N: usize>(draft: &mut Draft<Self, N, S>) -> &mut [u8] {
        let end = draft.out.len() - S;
        // SAFETY: admission excluded the entire trailer before checking start.
        unsafe { draft.out.get_unchecked_mut(draft.start..end) }
    }

    fn fill<const N: usize>(draft: Draft<Self, N, S>, bytes: &[u8; S]) -> Self {
        let end = draft.out.len() - S;
        // SAFETY: the exclusive frame still includes its admitted final S bytes.
        unsafe { draft.out.get_unchecked_mut(end..) }.copy_from_slice(bytes);
        draft.out
    }
}
