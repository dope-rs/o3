use std::{array, ops::Range};

use crate::mem;

/// Quantities for K consecutive axes starting at F in an N-axis account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Request<W: mem::raw::Word, const N: usize, const F: usize, const K: usize>([W; K]);

impl<W: mem::raw::Word, const N: usize, const F: usize, const K: usize> Request<W, N, F, K> {
    const VALID: () = assert!(F <= N && K <= N - F);

    pub const fn new(values: [W; K]) -> Self {
        let () = Self::VALID;
        Self(values)
    }

    /// Splits the quantities at axis G without transferring any credit.
    pub fn split<const L: usize, const G: usize, const R: usize>(
        self,
    ) -> (Request<W, N, F, L>, Request<W, N, G, R>) {
        const { assert!(L <= K && G == F + L && R == K - L) };
        (
            Request(array::from_fn(|i| self.0[i])),
            Request(array::from_fn(|i| self.0[L + i])),
        )
    }
}

// SAFETY: VALID bounds the immutable K words. All omitted axes stay zero.
unsafe impl<W: mem::raw::Word, const N: usize, const F: usize, const K: usize>
    mem::raw::Amount<N, W> for Request<W, N, F, K>
{
    const AXES: Range<usize> = {
        let () = Self::VALID;
        F..F + K
    };

    fn get(self) -> [W; N] {
        let mut axes = [W::ZERO; N];
        axes[Self::AXES].copy_from_slice(&self.0);
        axes
    }
}
