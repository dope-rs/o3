use std::marker::PhantomData;

use crate::depot::queue::links;

mod vacant;

pub struct At<'a, O: ?Sized, K> {
    owner: &'a O,
    index: links::Index,
    role: PhantomData<K>,
}

impl<'a, O: ?Sized, K> At<'a, O, K> {
    /// # Safety
    /// This index belongs to this exact owner for role K throughout the loan.
    pub(in crate::depot::queue) const unsafe fn new(owner: &'a O, index: links::Index) -> Self {
        Self {
            owner,
            index,
            role: PhantomData,
        }
    }

    pub(in crate::depot::queue) const fn parts(&self) -> (&'a O, links::Index) {
        (self.owner, self.index)
    }
}
