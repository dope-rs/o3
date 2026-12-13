use crate::depot::arena::slab::sibling::{Key, Shared, Table};
use crate::{
    alloc::tail,
    base::cell::region,
    depot::{
        self, Bounds,
        arena::linked::row,
        queue::{
            indexed::fifo,
            pool,
            resident::fifo::{Grants, Head, Permit},
        },
    },
    mem,
};

pub trait Column: Width {}

impl<C: Width> Column for C {}

pub trait Width {
    fn check(&mut self, count: usize) -> Result<(), Bounds>;
}

pub(super) fn check(count: usize, capacity: usize) -> Result<(), Bounds> {
    if count != capacity {
        return Err(Bounds {
            index: count,
            capacity,
        });
    }
    Ok(())
}

impl Width for () {
    fn check(&mut self, _: usize) -> Result<(), Bounds> {
        Ok(())
    }
}

impl<A: Width, B: Width> Width for (A, B) {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        self.0.check(count)?;
        self.1.check(count)
    }
}

impl<C: Width> Width for Option<C> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        if let Some(column) = self {
            column.check(count)?;
        }
        Ok(())
    }
}

impl<T> Width for Box<[T]> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        check(count, self.len())
    }
}

impl<T, K, L: Copy, B, C, S> Width for Table<row::Slab<'_, T, K, L, B, C>, Box<[S]>> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        self.columns.check(count)
    }
}

pub struct Permits<'d, G: Copy, I: depot::raw::Compact, V, const ID: u8>(
    region::Value<region::Identity<'d, ID>, Grants<G, I, V>>,
);

impl<'d, G: Copy, I: depot::raw::Compact + Unpin, V, const ID: u8> Permits<'d, G, I, V, ID> {
    pub fn new(grants: region::Value<region::Identity<'d, ID>, Grants<G, I, V>>) -> Self {
        Self(grants)
    }

    pub fn front<'a>(
        &'a self,
        token: &'a mut region::Token<region::Identity<'d, ID>>,
    ) -> Option<Head<'a, G, V>> {
        token.borrow_mut(&self.0).front()
    }
}

impl<'d, P, const MAX: u32, G: Copy, I: depot::raw::Compact + Unpin, V, const ID: u8>
    Shared<'d, P, MAX, Permits<'d, G, I, V, ID>>
{
    pub fn permit<'a>(
        &'a self,
        key: Key<'d, P, MAX>,
        token: &'a mut region::Token<region::Identity<'d, ID>>,
    ) -> Permit<'a, G, V> {
        let grants = token.borrow_mut(&self.column.0);
        Permit::from(unsafe { depot::raw::Proof::physical(grants, key.link()) })
    }
}

impl<G: Copy, I: depot::raw::Compact, V, const ID: u8> Width for Permits<'_, G, I, V, ID> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        check(count, self.0.get_mut().capacity().get())
    }
}

impl<T, S, const TRACK: bool> Width for pool::Lanes<T, S, TRACK> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        check(count, self.len())
    }
}

impl<I: depot::raw::Compact> Width for fifo::List<(), I> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        check(count, self.capacity())
    }
}

impl<'d, H: 'd, T: 'd, R> Width for mem::Lease<R>
where
    R: mem::Return<Item = tail::raw::Portion<'d, H, T>>,
{
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        check(count, self.item().count().get() as usize)
    }
}
