use std::marker::PhantomData;

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{
        self, capacity,
        queue::{links, resident},
    },
};

pub(super) mod lanes;
pub(super) mod registry;
pub(super) mod table;

#[repr(transparent)]
pub(super) struct Rows<T> {
    pub(super) entries: array::raw::Block<depot::raw::Node<T>, capacity::Count, links::raw::Chain>,
    thread: PhantomData<ThreadBound>,
}

impl<T> Rows<T> {
    pub(super) fn try_new<const FREE: bool>(count: capacity::Count) -> Result<Self, alloc::Error>
    where
        T: Default,
    {
        let block = array::raw::Block::try_new(count, links::raw::Chain::new())?;
        Ok(Self {
            entries: resident::seed::<FREE, _, _>(array::raw::Fill::new(block)),
            thread: PhantomData,
        })
    }

    pub(super) fn view(&self, index: links::Index) -> resident::raw::View<'_, T> {
        resident::raw::View::new(unsafe {
            depot::raw::Proof::initialized((self.entries.as_ref(), index))
        })
    }

    pub(super) fn append(&self, view: &resident::raw::View<'_, T>) {
        unsafe {
            self.entries
                .state()
                .link_back::<0, _>(&*self.entries, *view.key(), view.hook())
        }
    }

    pub(super) fn detach<'a, const FRONT: bool>(
        &'a self,
        view: &'a resident::raw::View<'_, T>,
    ) -> links::raw::Detached<'a> {
        unsafe {
            self.entries
                .state()
                .detach_hook::<FRONT, 0, _>(&*self.entries, *view.key(), view.hook())
                .0
        }
    }
}
