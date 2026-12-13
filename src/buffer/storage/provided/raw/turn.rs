use std::{cell::Cell, marker::PhantomData, num::NonZero, ops::Range};

use crate::{
    base::marker::ThreadBound,
    buffer::{self, resident, storage::provided, write::consume},
};

#[repr(transparent)]
pub struct Turn<'turn, 'd, T, K, Loan = ()> {
    view: T,
    marker: PhantomData<(Cell<&'turn ()>, &'d (), ThreadBound, K, Loan)>,
}

type Head<'a, 'turn, 'd, T, K> = Turn<'turn, 'd, T, K, &'a mut Turn<'turn, 'd, (), K>>;

type Prefix<'a, 'd, P> =
    provided::raw::Slice<&'a mut [u8], &'a provided::raw::Owner<'d, provided::raw::Paid<P>>>;

impl<'a, 'd, P: resident::Payer, K> Turn<'a, 'd, Prefix<'a, 'd, P>, K> {
    pub fn from_prefix(view: Prefix<'a, 'd, P>) -> Self {
        Self {
            view,
            marker: PhantomData,
        }
    }
}

impl<'turn, 'd, T: provided::Mutable<'d>, K> Turn<'turn, 'd, T, K> {
    pub fn new(view: T, _: K) -> Self {
        Self {
            view,
            marker: PhantomData,
        }
    }

    pub fn into_inner(self, _: K) -> T {
        self.view
    }

    pub fn len(&self) -> usize {
        self.view.as_ref().len()
    }

    pub fn is_empty(&self) -> bool {
        self.view.as_ref().is_empty()
    }

    pub fn try_take(
        &mut self,
        amount: NonZero<usize>,
    ) -> Result<Head<'_, 'turn, 'd, T::Prefix<'_>, K>, consume::Error> {
        Ok(Turn {
            view: self.view.try_take(amount)?,
            marker: PhantomData,
        })
    }
}

impl<T, K, L> Turn<'_, '_, T, K, L> {
    pub fn get(&self, _: K) -> &T {
        &self.view
    }
}

impl<T: AsRef<[u8]>, K, L> AsRef<[u8]> for Turn<'_, '_, T, K, L> {
    fn as_ref(&self) -> &[u8] {
        self.view.as_ref()
    }
}

impl<T: AsMut<[u8]>, K, L> AsMut<[u8]> for Turn<'_, '_, T, K, L> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.view.as_mut()
    }
}

unsafe impl<T: buffer::raw::Source, K, L> buffer::raw::Source for Turn<'_, '_, T, K, L> {}

unsafe impl<T: buffer::raw::Mutable, K, L> buffer::raw::Mutable for Turn<'_, '_, T, K, L> {}

unsafe impl<'a, 'd, T: provided::Mutable<'d>, K, L> buffer::raw::Freeze for Turn<'a, 'd, T, K, L> {
    type Output = Turn<'a, 'd, T::Output, K, L>;

    fn freeze(self) -> Self::Output {
        Turn {
            view: self.view.freeze(),
            marker: self.marker,
        }
    }
}

unsafe impl<'d, T: provided::Mutable<'d> + buffer::raw::Store, K> buffer::raw::Store
    for Turn<'_, 'd, T, K>
{
    fn restrict(slice: buffer::raw::Input<&mut Self, Range<usize>>) {
        let (source, range) = slice.into_parts();
        T::project(unsafe { buffer::raw::Input::from_parts(&mut source.view, range) });
    }
}
