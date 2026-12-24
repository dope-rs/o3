use std::ptr;

pub struct Vacant<'a, T>(&'a mut Option<T>);

pub struct Occupied<'a, T>(&'a mut Option<T>);

pub enum Entry<'a, T> {
    Vacant(Vacant<'a, T>),
    Occupied(Occupied<'a, T>),
}

/// what was taken, and the place it left
pub struct Evict<'a, T> {
    pub value: T,
    pub place: Vacant<'a, T>,
}

impl<'a, T> Vacant<'a, T> {
    pub fn insert(self, item: T) -> Occupied<'a, T> {
        // SAFETY: a `Vacant` option holds nothing that would have to be dropped
        unsafe { ptr::write(self.0, Some(item)) }
        Occupied(self.0)
    }
}

impl<'a, T> Occupied<'a, T> {
    pub fn get_mut(&mut self) -> &mut T {
        Occupied(&mut *self.0).into_mut()
    }

    pub fn into_mut(self) -> &'a mut T {
        // SAFETY: an `Occupied` option holds its one element, and hands it on by ending
        unsafe { &mut *self.0.as_mut_slice().as_mut_ptr() }
    }

    pub fn take(mut self) -> Evict<'a, T> {
        // SAFETY: the element leaves once, for the option says `None` right after it
        let value = unsafe {
            use std::ptr::read;
            let value = read(self.get_mut());
            ptr::write(self.0, None);
            value
        };
        Evict {
            value,
            place: Vacant(self.0),
        }
    }

    pub fn clear(self) -> Vacant<'a, T> {
        *self.0 = None;
        Vacant(self.0)
    }
}

impl<'a, T> Entry<'a, T> {
    pub const fn at(cell: &'a mut Option<T>) -> Self {
        match cell {
            None => Self::Vacant(Vacant(cell)),
            Some(_) => Self::Occupied(Occupied(cell)),
        }
    }
}
