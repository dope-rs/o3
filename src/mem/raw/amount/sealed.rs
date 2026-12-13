use std::{cell, hint, ops};

use crate::mem::credit::fair;

/// # Safety
/// `get` returns the immutable component vector; AXES is within 0..N and omitted axes are zero.
/// Every operation preserves exact admission, all-or-nothing commit and conserved refunds.
pub unsafe trait Amount<const N: usize, W: crate::mem::raw::Word>: Copy + Eq {
    const AXES: ops::Range<usize> = 0..N;

    fn get(self) -> [W; N];

    /// The portion of an axis request that exceeds the lane's unused reserve.
    fn shared_need(held: W, reserve: W, amount: W) -> W {
        amount.sub_or_zero(reserve.sub_or_zero(held))
    }

    fn try_acquire<const COMMIT: bool>(
        self,
        held: &cell::Cell<[W; N]>,
        shared: &cell::Cell<[W; N]>,
        reserve: &[W; N],
    ) -> Result<(), fair::Cause<W, N>> {
        let amount = self.get();
        let held = held.as_array_of_cells();
        let shared = shared.as_array_of_cells();
        let mut next = [(W::ZERO, W::ZERO); N];
        for index in Self::AXES {
            let current = held[index].get();
            let request = amount[index];
            let Some(total) = current.checked_add(request) else {
                hint::cold_path();
                return Err(fair::Cause::Overflow {
                    axis: fair::Axis::<N>::ALL[index],
                    held: current,
                    requested: request,
                });
            };
            let required = Self::shared_need(current, reserve[index], request);
            let spare = shared[index].get();
            if required > spare {
                return Err(fair::Cause::Exhausted {
                    axis: fair::Axis::<N>::ALL[index],
                    required,
                    available: spare,
                });
            }
            if COMMIT {
                next[index] = (total, spare - required);
            }
        }
        if COMMIT {
            for index in Self::AXES {
                let (owned, spare) = next[index];
                held[index].set(owned);
                shared[index].set(spare);
            }
        }
        Ok(())
    }

    /// # Safety
    /// Exact held-plus-amount sums fit W and all shared demand remains available.
    unsafe fn acquire(
        self,
        held: &cell::Cell<[W; N]>,
        shared: &cell::Cell<[W; N]>,
        reserve: &[W; N],
    ) {
        let amount = self.get();
        let held = held.as_array_of_cells();
        let shared = shared.as_array_of_cells();
        for axis in Self::AXES {
            let current = held[axis].get();
            let required = Self::shared_need(current, reserve[axis], amount[axis]);
            held[axis].set(current + amount[axis]);
            shared[axis].set(shared[axis].get() - required);
        }
    }

    fn demand(self, held: &cell::Cell<[W; N]>, reserve: &[W; N]) -> [W; N] {
        let amount = self.get();
        let held = held.as_array_of_cells();
        let mut need = [W::ZERO; N];
        for axis in Self::AXES {
            need[axis] = Self::shared_need(held[axis].get(), reserve[axis], amount[axis]);
        }
        need
    }

    /// # Safety
    /// These exact accounts hold this acquisition; conserved capacity bounds its refund.
    unsafe fn release(
        self,
        held: &cell::Cell<[W; N]>,
        shared: &cell::Cell<[W; N]>,
        reserve: &[W; N],
    ) {
        let amount = self.get();
        let held = held.as_array_of_cells();
        let shared = shared.as_array_of_cells();
        for axis in Self::AXES {
            unsafe { Self::refund_axis(amount[axis], &held[axis], &shared[axis], reserve[axis]) };
        }
    }

    /// Returns the held balance after refunding one axis.
    /// # Safety
    /// These exact accounts hold the acquisition, and conserved capacity bounds its refund.
    unsafe fn refund_axis(
        amount: W,
        held: &cell::Cell<W>,
        shared: &cell::Cell<W>,
        reserve: W,
    ) -> W {
        let current = held.get();
        let left = current - amount;
        held.set(left);
        shared.set(shared.get() + current.sub_or_zero(reserve).min(amount));
        left
    }
}

// SAFETY: the array is its own immutable component vector.
unsafe impl<const N: usize, W: crate::mem::raw::Word> Amount<N, W> for [W; N] {
    fn get(self) -> [W; N] {
        self
    }
}
