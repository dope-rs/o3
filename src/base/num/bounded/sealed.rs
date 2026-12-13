use std::num::NonZero;

use crate::base::num::bounded::NonZeroUsize;

/// Retains an already-proven nonzero count within its exact upper bound.
///
/// # Safety
/// `value` satisfies `1..=MAX`.
pub(crate) const unsafe fn nonzero_usize<const MAX: usize>(value: usize) -> NonZeroUsize<1, MAX> {
    let () = NonZeroUsize::<1, MAX>::RANGE;
    // SAFETY: the caller proves value is nonzero and no greater than MAX.
    NonZeroUsize(unsafe { NonZero::new_unchecked(value) })
}
