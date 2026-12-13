use crate::mem::{self, slot};
use std::{marker::PhantomData, mem::ManuallyDrop, ptr::NonNull};

#[repr(transparent)]
pub struct Borrow<'p, T>(ManuallyDrop<slot::raw::Guard<'p, T>>);

impl<'p, T> Borrow<'p, T> {
    pub fn new(value: &'p mut T) -> Self {
        Self(ManuallyDrop::new(slot::raw::Guard::new(value)))
    }

    pub fn get(&self) -> &T {
        self.0.get()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }

    pub fn into_mut(self) -> &'p mut T {
        ManuallyDrop::into_inner(self.0).detach()
    }
}

const _: () = assert!(size_of::<Borrow<'_, ()>>() == size_of::<usize>());

#[must_use]
pub struct Loan<'a, C, T> {
    root: NonNull<C>,
    field: Borrow<'a, mem::raw::Storage<T>>,
    borrow: PhantomData<&'a mut C>,
}

impl<'a, C, T> Loan<'a, C, T> {
    pub fn select(
        root: &'a mut C,
        field: impl for<'b> FnOnce(&'b mut C) -> &'b mut mem::raw::Storage<T>,
    ) -> Result<Self, &'a mut C> {
        let mut root = NonNull::from(root);
        let field = field(unsafe { root.as_mut() });
        if field.get().is_none() {
            return Err(unsafe { root.as_mut() });
        }
        Ok(Self {
            root,
            field: Borrow::new(field),
            borrow: PhantomData,
        })
    }

    pub fn get(&self) -> &T {
        unsafe { self.field.get().project() }
    }

    pub fn get_mut(&mut self) -> &mut T {
        unsafe { self.field.get_mut().project_mut() }
    }

    pub fn take(mut self) -> (T, &'a mut C) {
        let value = unsafe { self.field.into_mut().occupy() }.take().0;
        (value, unsafe { self.root.as_mut() })
    }

    pub fn clear(self) -> &'a mut C {
        self.take().1
    }
}
