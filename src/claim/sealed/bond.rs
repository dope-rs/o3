use std::{mem, ops};

/// what has to be done with a value at its end
pub trait Annul<T>: Sized {
    fn annul(self, live: T);
}

/// a value with a duty that is done once, when it ends
#[must_use]
pub struct Bond<T, D: Annul<T>> {
    live: mem::ManuallyDrop<T>,
    duty: mem::ManuallyDrop<D>,
}

impl<T, D: Annul<T>> Bond<T, D> {
    pub const fn arm(live: T, duty: D) -> Self {
        const { assert!(size_of::<Self>() == size_of::<(T, D)>()) }
        Self {
            live: mem::ManuallyDrop::new(live),
            duty: mem::ManuallyDrop::new(duty),
        }
    }
}

impl<T, D: Annul<T>> Drop for Bond<T, D> {
    fn drop(&mut self) {
        // SAFETY: the end of this value, nobody reads its halves after it
        let (live, duty) = unsafe {
            let live = mem::ManuallyDrop::take(&mut self.live);
            (live, mem::ManuallyDrop::take(&mut self.duty))
        };
        duty.annul(live);
    }
}

impl<T, D: Annul<T>> ops::Deref for Bond<T, D> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.live
    }
}

impl<T, D: Annul<T>> ops::DerefMut for Bond<T, D> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.live
    }
}
