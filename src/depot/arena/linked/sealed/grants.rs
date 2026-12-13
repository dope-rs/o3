use std::{cell::Cell, marker::PhantomData, mem, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, array},
    base::cell::region,
    depot::{self, arena::linked::fifo::ends, queue::links},
};

type Position = NonZero<u32>;
type Brand<'id, P> = PhantomData<*mut (&'id (), P)>;
type Link = Cell<Option<Position>>;

struct Resident<T> {
    value: T,
    next: Link,
}

pub struct Grants<T, H> {
    rows: array::raw::Block<Resident<T>, Position, Link>,
    header: H,
}

#[repr(transparent)]
pub struct Binding<'id, P, S>(S, Brand<'id, P>);

#[must_use]
#[repr(transparent)]
pub struct Grant<'id, P>(Position, Brand<'id, P>);

#[must_use]
#[repr(transparent)]
pub struct Group<'id, P>(ends::Exclusive<Option<Position>>, Brand<'id, P>);

impl<T: Default, H> Grants<T, H> {
    pub const ROW_SIZE: usize = mem::size_of::<Resident<T>>();

    pub fn try_new(count: Position, header: H) -> Result<Self, alloc::Error> {
        let free = Link::new(Some(Position::MIN));
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(count, free)?);
        let mut rest = links::Index::positions(1..count.get());
        let rows = loop {
            fill = match fill.next() {
                ControlFlow::Continue(place) => place.insert(Resident {
                    value: T::default(),
                    next: Link::new(rest.next().map(links::Index::position)),
                }),
                ControlFlow::Break(rows) => break rows,
            };
        };
        Ok(Self { rows, header })
    }
}

impl<P, S: Copy> Copy for Binding<'_, P, S> {}

impl<P, S: Copy> Clone for Binding<'_, P, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'s, 'a, 'id, P, T, H, C> Binding<'id, P, &'s (&'a Grants<T, H>, C)> {
    pub fn new(source: &'s (&'a Grants<T, H>, C), _: region::Seed<'id, P>) -> Self {
        Self(source, PhantomData)
    }

    pub fn context(self) -> &'s C {
        &self.0.1
    }

    pub fn grants(self) -> Binding<'id, P, &'a Grants<T, H>> {
        Binding(self.0.0, self.1)
    }
}

impl<P> Default for Group<'_, P> {
    fn default() -> Self {
        Self(ends::Exclusive::empty(), PhantomData)
    }
}

impl<'a, 'id, P, T, H> Binding<'id, P, &'a Grants<T, H>> {
    fn row(self, index: Position) -> &'a Resident<T> {
        unsafe { self.0.rows.get_unchecked((index.get() - 1) as usize) }
    }

    pub fn header(self) -> &'a H {
        &self.0.header
    }

    fn pop(self, head: &Link) -> Option<(&'a T, Grant<'id, P>)> {
        let index = head.get()?;
        let row = self.row(index);
        head.set(row.next.take());
        Some((&row.value, Grant(index, self.1)))
    }

    pub fn take(self) -> Option<Grant<'id, P>> {
        Some(self.pop(self.0.rows.state())?.1)
    }

    pub fn put(self, grant: Grant<'id, P>) {
        let free = self.0.rows.state();
        self.row(grant.0).next.set(free.replace(Some(grant.0)));
    }

    pub fn get(self, grant: &Grant<'id, P>) -> &'a T {
        &self.row(grant.0).value
    }

    pub fn push_back(self, group: &mut Group<'id, P>, grant: Grant<'id, P>) {
        let previous = group.0.back();
        if let Some(tail) = previous {
            self.row(tail).next.set(Some(grant.0));
        }
        ends::Exclusive::push_back(unsafe {
            depot::raw::Proof::insert(&mut group.0, grant.0, previous)
        });
    }

    pub fn drain(self, group: Group<'id, P>) -> impl Iterator<Item = (&'a T, Grant<'id, P>)> {
        Binding((self.0, Link::new(group.0.head())), self.1)
    }
}

impl<'a, 'id, P, T, H> Iterator for Binding<'id, P, (&'a Grants<T, H>, Link)> {
    type Item = (&'a T, Grant<'id, P>);

    fn next(&mut self) -> Option<Self::Item> {
        let (owner, head) = &self.0;
        Binding(*owner, self.1).pop(head)
    }
}

const _: () = {
    assert!(mem::size_of::<Grant<'_, ()>>() == 4);
    assert!(mem::size_of::<Option<Grant<'_, ()>>>() == 4);
    assert!(mem::size_of::<Group<'_, ()>>() == 8);
    assert!(mem::size_of::<Binding<'_, (), &Grants<u8, ()>>>() == mem::size_of::<usize>());
};
