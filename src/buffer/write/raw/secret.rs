use crate::buffer::{
    pool::{Fragments, Pool, Span, Width, owners::Plain, state::Uninit},
    write::sealed::output,
};
use crate::depot::capacity;
use std::cell::Cell;

pub struct Secret<const N: usize, const S: usize> {
    bytes: Cell<[u8; N]>,
    live: Cell<bool>,
}

impl<const N: usize, const S: usize> Default for Secret<N, S> {
    fn default() -> Self {
        const { assert!(S > 0 && S <= N) }
        Self {
            bytes: Cell::new([0; N]),
            live: Cell::new(false),
        }
    }
}

impl<const N: usize, const S: usize> Secret<N, S> {
    pub fn try_install(&self, bytes: &[u8; N]) -> Result<(), capacity::Full> {
        if self.live.get() {
            return Err(capacity::Full);
        }
        self.bytes.set(*bytes);
        self.live.set(true);
        Ok(())
    }

    pub fn prefix<const P: usize>(&self) -> Option<[u8; P]> {
        const { assert!(P == N - S) }
        if !self.live.get() {
            return None;
        }
        Some(unsafe { self.bytes.as_ptr().cast::<[u8; P]>().read() })
    }

    pub fn copy<const M: usize>(
        &self,
        pool: &Pool<Uninit, Plain<Width<M>>>,
        head: &[u8; N],
    ) -> Option<Span<Plain<Width<M>>>> {
        let bytes = unsafe { &*self.bytes.as_ptr() };
        pool.copy(Fragments::new([head, bytes]))
    }

    pub fn clear(&self) {
        if self.live.replace(false) {
            self.erase();
        }
    }

    fn erase(&self) {
        let tail = self.bytes.as_ptr().cast::<u8>().wrapping_add(N - S);
        unsafe { output::zero::<S>(tail.cast()) };
    }
}

impl<const N: usize, const S: usize> Drop for Secret<N, S> {
    fn drop(&mut self) {
        if *self.live.get_mut() {
            self.erase();
        }
    }
}
