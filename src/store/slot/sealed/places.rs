use std::ptr;

pub trait Place: Sized {
    type Stay;
    type Item;
    fn fill(self, item: Self::Item) -> Self::Stay;
    fn edit(stay: &mut Self::Stay) -> &mut Self::Item;
    fn clear(stay: Self::Stay) -> Evict<Self>;
}

#[repr(transparent)]
pub struct Hollow<S>(S);

#[repr(transparent)]
pub struct Seated<S: Place>(S::Stay);

pub enum Occupy<S: Place> {
    Bare(Hollow<S>),
    Ripe(Seated<S>),
}

pub struct Evict<S: Place> {
    pub value: S::Item,
    pub place: Hollow<S>,
}

impl<T> Place for &mut Option<T> {
    type Stay = Self;
    type Item = T;

    fn fill(self, item: T) -> Self::Stay {
        // SAFETY: vacant option owned exclusively by Hollow
        unsafe { ptr::write(self, Some(item)) }
        self
    }

    fn edit(stay: &mut Self::Stay) -> &mut T {
        Seated(&mut **stay).into_mut()
    }

    fn clear(mut stay: Self::Stay) -> Evict<Self> {
        // SAFETY: exclusive withdrawal and tag retirement by consuming Seated
        let value = unsafe {
            use std::ptr::read;

            let value = read(Self::edit(&mut stay));
            ptr::write(stay, None);
            value
        };
        Evict {
            value,
            place: Hollow(stay),
        }
    }
}

impl<S: Place> Hollow<S> {
    pub fn insert(self, item: S::Item) -> Seated<S> {
        Seated(self.0.fill(item))
    }
}

impl<'a, T> Hollow<&'a mut Option<T>> {
    pub fn vacate(site: &'a mut Option<T>) -> Self {
        *site = None;
        Self(site)
    }
}

impl<S: Place> Seated<S> {
    pub fn get_mut(&mut self) -> &mut S::Item {
        S::edit(&mut self.0)
    }

    pub fn take(self) -> Evict<S> {
        S::clear(self.0)
    }
}

impl<'a, T> Seated<&'a mut Option<T>> {
    pub fn clear(self) -> Hollow<&'a mut Option<T>> {
        Hollow::vacate(self.0)
    }

    pub fn into_mut(self) -> &'a mut T {
        // SAFETY: a Seated option holds its one element, and hands it on by ending
        unsafe { &mut *self.0.as_mut_slice().as_mut_ptr() }
    }
}

impl<'a, T> Occupy<&'a mut Option<T>> {
    pub const fn at(cell: &'a mut Option<T>) -> Self {
        match cell {
            None => Self::Bare(Hollow(cell)),
            Some(_) => Self::Ripe(Seated(cell)),
        }
    }
}
