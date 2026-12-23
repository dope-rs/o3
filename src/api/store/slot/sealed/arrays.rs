use crate::proof::range;
use std::num;

/// an array of `N`, asked for a place or an end that is proven to lie inside of it
///
/// ```
/// use o3::{proof::range::Fitted, store::slot::Ordinal as _};
///
/// let row = [2, 3, 5, 7];
/// assert_eq!(row.at(Fitted::fixed::<4>()), &7);
/// assert_eq!(row.front(Fitted::fixed::<2>()), [2, 3]);
/// ```
pub trait Ordinal<const N: usize> {
    type Item;
    type Front;

    fn at(self, slot: range::Fitted<num::NonZeroUsize, range::Degree<N>>) -> Self::Item;
    fn front(self, end: range::Fitted<usize, range::Degree<N>>) -> Self::Front;
}

impl<'a, T, const N: usize> Ordinal<N> for &'a [T; N] {
    type Item = &'a T;
    type Front = &'a [T];

    fn at(self, slot: range::Fitted<num::NonZeroUsize, range::Degree<N>>) -> Self::Item {
        // SAFETY: fitted ordinal inside the borrowed array
        unsafe { self.get_unchecked(slot.prior().get()) }
    }

    fn front(self, end: range::Fitted<usize, range::Degree<N>>) -> Self::Front {
        // SAFETY: an end within `N` of the borrowed array
        unsafe { self.get_unchecked(..end.get()) }
    }
}

impl<'a, T, const N: usize> Ordinal<N> for &'a mut [T; N] {
    type Item = &'a mut T;
    type Front = &'a mut [T];

    fn at(self, slot: range::Fitted<num::NonZeroUsize, range::Degree<N>>) -> Self::Item {
        // SAFETY: fitted ordinal inside the exclusive array
        unsafe { self.get_unchecked_mut(slot.prior().get()) }
    }

    fn front(self, end: range::Fitted<usize, range::Degree<N>>) -> Self::Front {
        // SAFETY: an end within `N` of the exclusive array
        unsafe { self.get_unchecked_mut(..end.get()) }
    }
}
