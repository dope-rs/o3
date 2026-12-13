use crate::{
    alloc,
    depot::{
        self,
        arena::linked::{self, fifo, head},
        queue::{
            indexed::keyed::{self, sealed::rows},
            links,
        },
    },
};
use std::marker::PhantomData;

pub trait Closed {}

pub trait Lane: Default + Closed {
    fn ready(&mut self) -> Option<&mut fifo::Fifo> {
        None
    }
}

impl Closed for () {}
impl Closed for fifo::Fifo {}
impl Lane for () {}

impl Lane for fifo::Fifo {
    fn ready(&mut self) -> Option<&mut fifo::Fifo> {
        Some(self)
    }
}

#[derive(Default)]
pub struct Fields<F> {
    head: head::List,
    output: F,
}

pub struct Parts<T, F> {
    pub(super) arena: depot::raw::Arena<T>,
    output: PhantomData<fn() -> F>,
}

impl<T, F: Lane> Closed for Parts<T, F> {}

impl<T, F: Lane> keyed::Schedule for Parts<T, F> {
    type Fields = Fields<F>;
    type Plan = usize;

    fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        Ok(Self {
            arena: depot::raw::Arena::try_new(capacity)?,
            output: PhantomData,
        })
    }
}

pub struct View<'a, R, T, F> {
    pub(super) node: &'a rows::Item<R, Fields<F>>,
    pub(super) arena: &'a depot::raw::Arena<T>,
}

impl<'a, R, T, F> View<'a, R, T, F> {
    pub fn get(&self) -> &'a R {
        &self.node.value
    }

    pub fn gaps(&self) -> linked::Iter<'a, T> {
        depot::raw::Arena::iter(unsafe {
            depot::raw::Proof::same(self.arena, &self.node.fields.head)
        })
    }
}

pub struct Write<'a, R, T, F> {
    pub(super) node: &'a mut rows::Item<R, Fields<F>>,
    pub(super) arena: &'a depot::raw::Arena<T>,
}

impl<R, T, F: Lane> Write<'_, R, T, F> {
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.node.value
    }

    pub fn clear(&mut self) {
        while depot::raw::Arena::pop_front(unsafe {
            depot::raw::Proof::same(self.arena, &mut self.node.fields.head)
        })
        .is_some()
        {}
        if let Some(ready) = self.node.fields.output.ready() {
            let mut queue =
                depot::raw::Arena::queue(unsafe { depot::raw::Proof::same(self.arena, ready) });
            while queue.pop_front().is_some() {}
        }
    }
}

impl<R, T> Write<'_, R, T, fifo::Fifo> {
    pub fn ready_count(&self) -> usize {
        self.node.fields.output.len()
    }

    pub fn pop_front(&mut self) -> Option<T> {
        depot::raw::Arena::queue(unsafe {
            depot::raw::Proof::same(self.arena, &mut self.node.fields.output)
        })
        .pop_front()
    }
}

type Reserve<'a, T> = linked::raw::Reserve<T, &'a linked::raw::Store<T>>;

pub struct Batch<'a, R, T, F> {
    pub(super) nodes: &'a mut [rows::Item<R, Fields<F>>],
    pub(super) arena: &'a depot::raw::Arena<T>,
    pub(super) reserve: Reserve<'a, T>,
}

impl<'a, R, T, F> Batch<'a, R, T, F> {
    pub fn edit(&mut self, index: links::Index) -> Option<(&mut R, Edit<'_, 'a, T, F>)> {
        let node = self.nodes.get_mut(index.get())?;
        Some((
            &mut node.value,
            Edit {
                fields: &mut node.fields,
                arena: self.arena,
                reserve: &mut self.reserve,
            },
        ))
    }
}

pub struct Edit<'b, 'a, T, F> {
    fields: &'b mut Fields<F>,
    arena: &'a depot::raw::Arena<T>,
    reserve: &'b mut Reserve<'a, T>,
}

impl<'a, T, F> Edit<'_, 'a, T, F> {
    pub fn try_insert<K: Ord + ?Sized>(&mut self, value: T) -> Result<(), T>
    where
        T: AsRef<K>,
    {
        let Some(credit) = self.reserve.try_credit() else {
            return Err(value);
        };
        let key = value.as_ref();
        let mut cursor = depot::raw::Arena::cursor(unsafe {
            depot::raw::Proof::same(self.arena, &mut self.fields.head)
        });
        while let Some(node) = cursor.current() {
            if node.as_ref() >= key {
                break;
            }
            cursor.advance();
        }
        linked::raw::Cursor::insert_from(
            unsafe { depot::raw::Proof::same(&mut cursor, credit) },
            value,
        );
        Ok(())
    }

    pub fn take_through<K: Ord + ?Sized>(&mut self, key: &K) -> Option<(T, Taken<'_, 'a, T, F>)>
    where
        T: AsRef<K>,
    {
        let front = depot::raw::Arena::front_entry(unsafe {
            depot::raw::Proof::same(self.arena, &mut self.fields.head)
        })?;
        if front.get().as_ref() > key {
            return None;
        }
        let (value, slot) = front.take();
        Some((
            value,
            Taken {
                slot,
                reserve: self.reserve,
                output: &mut self.fields.output,
            },
        ))
    }
}

impl<T> Edit<'_, '_, T, fifo::Fifo> {
    pub fn try_push(&mut self, value: T) -> Result<(), T> {
        let Some(credit) = self.reserve.try_credit() else {
            return Err(value);
        };
        let slot = linked::raw::Reserve::claim(credit, value);
        linked::raw::Live::push_back(unsafe {
            depot::raw::Proof::append(slot, &mut self.fields.output)
        });
        Ok(())
    }
}

pub struct Taken<'b, 'a, T, F> {
    slot: linked::raw::Vacant<T, &'a linked::raw::Store<T>>,
    reserve: &'b mut Reserve<'a, T>,
    output: &'b mut F,
}

impl<T, F> Taken<'_, '_, T, F> {
    pub fn recycle(self) {
        linked::raw::Reserve::recycle(unsafe { depot::raw::Proof::same(self.reserve, self.slot) });
    }
}

impl<T> Taken<'_, '_, T, fifo::Fifo> {
    pub fn push_back(self, value: T) {
        linked::raw::Live::push_back(unsafe {
            depot::raw::Proof::append(self.slot.insert(value), self.output)
        });
    }
}
