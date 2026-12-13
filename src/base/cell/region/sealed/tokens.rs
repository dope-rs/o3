use std::{cell, marker, mem, pin};

use crate::base::cell::{
    Pair, brand,
    region::{Ordinal, Rank, Sealed},
};

/// The invariant identity of one generative region.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Identity<'id, const ID: u8 = 0, P = ()>(marker::PhantomData<(*mut &'id (), P)>);

#[repr(transparent)]
pub struct Seed<'id, P = (), N = ()>(marker::PhantomData<(*mut &'id (), P, N)>);

type Split<'id, P, N> = (Seed<'id, P, (N,)>, Seed<'id, (P, N)>);

#[repr(transparent)]
pub struct Cells<B: Sealed>(marker::PhantomData<B>);

/// Exclusive access issued only by a generative scope.
#[repr(transparent)]
pub struct Token<B: Sealed> {
    proof: Cells<B>,
}

/// One cell whose access permission belongs to exactly one brand.
#[derive(Debug)]
#[repr(transparent)]
pub struct Value<B: Sealed, T> {
    value: cell::UnsafeCell<T>,
    brand: marker::PhantomData<B>,
}

impl<const ID: u8, P> Clone for Identity<'_, ID, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<const ID: u8, P> Copy for Identity<'_, ID, P> {}

impl<const ID: u8, P> Sealed for Identity<'_, ID, P> {}

impl<const ID: u8, P> Identity<'_, ID, P> {
    pub const fn bind<T>(self, value: T) -> Value<Self, T> {
        Value::new(value)
    }
}

impl Seed<'_> {
    pub fn scope<T: ?Sized, R>(
        root: &mut T,
        f: impl for<'id> FnOnce(Seed<'id>, &'id mut T) -> R,
    ) -> R {
        f(Seed(marker::PhantomData), root)
    }
}

impl<'id, P, N> Seed<'id, P, N> {
    pub const fn token(self) -> Token<Identity<'id, 0, P>> {
        Token::new()
    }

    pub const fn split(self) -> Split<'id, P, N> {
        (Seed(marker::PhantomData), Seed(marker::PhantomData))
    }
}

impl<'id, P, N: Ordinal, M> Seed<'id, (P, N), M> {
    pub const fn rank<const ID: u8>(self) -> Seed<'id, Rank<ID, P>> {
        const { assert!(N::AT == ID as usize) };
        Seed(marker::PhantomData)
    }
}

impl<B: Sealed> Token<B> {
    pub(in crate::base::cell) const fn new() -> Self {
        Self {
            proof: Cells(marker::PhantomData),
        }
    }

    pub const fn bind<T>(&self, value: T) -> Value<B, T> {
        Value::new(value)
    }
}

impl<B: Sealed> Cells<B> {
    pub fn from_token(token: &mut Token<B>) -> &mut Self {
        &mut token.proof
    }
}

impl<'id, const ID: u8, P> Cells<Identity<'id, ID, P>> {
    pub fn borrow<'a, T>(&'a self, value: &'a Value<Identity<'id, ID, P>, T>) -> &'a T {
        // SAFETY: the invariant brand matches this unique token and its shared loan.
        unsafe { &*value.value.get() }
    }

    pub fn borrow_mut<'a, T: Unpin>(
        &'a mut self,
        value: &'a Value<Identity<'id, ID, P>, T>,
    ) -> &'a mut T {
        // SAFETY: the exclusive matching token excludes other access; T is Unpin.
        unsafe { &mut *value.value.get() }
    }
}

impl<'id, const ID: u8, P> Token<Identity<'id, ID, P>> {
    pub fn borrow<'a, T>(&'a self, value: &'a Value<Identity<'id, ID, P>, T>) -> &'a T {
        self.proof.borrow(value)
    }

    pub fn borrow_mut<'a, T: Unpin>(
        &'a mut self,
        value: &'a Value<Identity<'id, ID, P>, T>,
    ) -> &'a mut T {
        self.proof.borrow_mut(value)
    }

    /// Copies the opaque identity proof for capabilities owned by this region.
    pub const fn proof(&self) -> Identity<'id, ID, P> {
        Identity(marker::PhantomData)
    }
}

impl<'id> Token<brand::Identity<'id>> {
    pub fn pin_mut<'a, T>(
        &'a mut self,
        value: pin::Pin<&'a Value<brand::Identity<'id>, T>>,
    ) -> pin::Pin<&'a mut T> {
        // SAFETY: the matching exclusive token excludes other access and Value pins T.
        unsafe { pin::Pin::new_unchecked(&mut *value.value.get()) }
    }

    pub fn borrow_pin<'a, T>(
        &'a self,
        value: pin::Pin<&'a Value<brand::Identity<'id>, T>>,
    ) -> pin::Pin<&'a T> {
        // SAFETY: the matching shared token excludes mutation and Value pins T.
        unsafe { pin::Pin::new_unchecked(&*value.value.get()) }
    }
}

impl<B: Sealed, T> Value<B, T> {
    const fn new(value: T) -> Self {
        Self {
            value: cell::UnsafeCell::new(value),
            brand: marker::PhantomData,
        }
    }
}

impl<const ID: u8, P, T> Value<Identity<'_, ID, P>, T> {
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    pub fn into_inner(self) -> T {
        self.value.into_inner()
    }
}

const _: () = {
    assert!(size_of::<Identity<'static>>() == 0);
    assert!(size_of::<Identity<'static, 1>>() == 0);
    assert!(size_of::<Seed<'static>>() == 0);
    assert!(!mem::needs_drop::<Seed<'static>>());
    assert!(size_of::<Seed<'static, ((), ((),)), ((),)>>() == 0);
    assert!(!mem::needs_drop::<Seed<'static, ((), ((),)), ((),)>>());
    assert!(size_of::<Identity<'static, 0, ((), ((),))>>() == 0);
    assert!(size_of::<Token<Identity<'static, 0, ((), ((),))>>>() == 0);
    assert!(size_of::<Value<Identity<'static, 0, ((), ())>, u64>>() == size_of::<u64>());
    assert!(size_of::<Token<Identity<'static>>>() == 0);
    assert!(size_of::<Cells<Identity<'static>>>() == 0);
    assert!(size_of::<Value<Identity<'static>, u64>>() == size_of::<u64>());
    assert!(align_of::<Value<Identity<'static>, u64>>() == align_of::<u64>());
    assert!(size_of::<Pair<'static>>() == 0);
    assert!(size_of::<Value<Identity<'static, 1>, u64>>() == size_of::<u64>());
    assert!(align_of::<Value<Identity<'static, 1>, u64>>() == align_of::<u64>());
    assert!(size_of::<Token<brand::Identity<'static>>>() == 0);
    assert!(size_of::<Value<brand::Identity<'static>, u64>>() == size_of::<u64>());
    assert!(align_of::<Value<brand::Identity<'static>, u64>>() == align_of::<u64>());
};
