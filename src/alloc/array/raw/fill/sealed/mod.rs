use std::{marker, mem, ops, ptr};

use crate::alloc::{self, array};
pub(in crate::alloc) use place::Place;

mod place;

/// Owns an unpublished backing and the initialized prefix written so far.
#[must_use = "dropping a writer releases its initialized prefix"]
pub struct Fill<B: array::raw::Site, P = ()> {
    prefix: Prefix<B>,
    phase: marker::PhantomData<P>,
}

struct Prefix<B: array::raw::Site> {
    site: B,
    len: usize,
}

pub struct Position<'a, P, S = ()>(P, usize, marker::PhantomData<&'a mut S>);

impl<'a, A, B, S> Position<'a, (A, B), S> {
    fn split(self) -> (Position<'a, A, S>, Position<'a, B, S>) {
        let Self((a, b), len, phase) = self;
        (Position(a, len, phase), Position(b, len, phase))
    }
}

impl<B: array::raw::Site> Drop for Prefix<B> {
    fn drop(&mut self) {
        Place::clear(Position(self.site.place(), self.len, marker::PhantomData));
    }
}

impl<B: array::raw::Site> Fill<B, array::raw::Vacant> {
    fn position(&mut self) -> Position<'_, B::Place, array::raw::Vacant> {
        Position(
            self.prefix.site.place(),
            self.prefix.len,
            marker::PhantomData,
        )
    }

    pub fn insert(mut self, value: B::Item) -> Fill<B> {
        Place::write(self.position(), value);
        self.advance()
    }

    pub fn as_mut_ptr(&mut self) -> B::Place {
        Place::add(self.position())
    }

    /// # Safety
    /// The admitted position of every plane is initialized.
    pub unsafe fn assume(self) -> Fill<B> {
        self.advance()
    }

    fn advance(mut self) -> Fill<B> {
        self.prefix.len += 1;
        Fill {
            prefix: self.prefix,
            phase: marker::PhantomData,
        }
    }
}

impl<B: array::raw::Site> Fill<B> {
    pub const fn new(site: B) -> Self {
        Self {
            prefix: Prefix { site, len: 0 },
            phase: marker::PhantomData,
        }
    }

    pub fn blank(self) -> B::Full
    where
        B::Item: alloc::Blank,
    {
        let mut fill = self;
        loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => vacant.insert(alloc::Blank::BLANK),
                ops::ControlFlow::Break(full) => return full,
            };
        }
    }

    pub fn next(self) -> ops::ControlFlow<B::Full, Fill<B, array::raw::Vacant>> {
        if self.prefix.len != self.prefix.site.extent() {
            return ops::ControlFlow::Continue(Fill {
                prefix: self.prefix,
                phase: marker::PhantomData,
            });
        }
        let (site, _) = self.into_parts();
        ops::ControlFlow::Break(site.settle(array::raw::Filled(marker::PhantomData)))
    }
}

impl<B: array::raw::Site, P> Fill<B, P> {
    pub const fn site(&self) -> &B {
        &self.prefix.site
    }

    pub const fn index(&self) -> usize {
        self.prefix.len
    }

    pub(crate) fn into_parts(self) -> (B, usize) {
        let prefix = mem::ManuallyDrop::new(self.prefix);
        (unsafe { ptr::read(&prefix.site) }, prefix.len)
    }
}

impl<T, P> Fill<array::raw::Block<mem::MaybeUninit<T>, usize>, P> {
    pub fn into_vec(self) -> Vec<T> {
        let (site, len) = self.into_parts();
        let mut values = site.spare();
        unsafe { values.set_len(len) };
        values
    }
}

const _: () = {
    type Plain = array::raw::Block<mem::MaybeUninit<u8>, usize>;
    assert!(mem::size_of::<array::raw::Filled<Plain>>() == 0);
    assert!(mem::size_of::<Fill<Plain>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Fill<Plain, array::raw::Vacant>>() == 3 * mem::size_of::<usize>());
};
