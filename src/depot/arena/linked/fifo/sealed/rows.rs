use std::{cell::Cell, mem, ptr::NonNull};

use crate::{
    alloc::{self, array},
    depot::{self, arena::linked::fifo::ends},
};

type Link<P> = Option<NonNull<Node<P>>>;

struct Node<P> {
    owner: Cell<Option<P>>,
    next: Cell<Link<P>>,
}

impl<P> alloc::Blank for Node<P> {
    const BLANK: Self = Self {
        owner: Cell::new(None),
        next: Cell::new(None),
    };
}

pub struct Residents<P: Copy> {
    rows: array::raw::Block<Node<P>, usize, ends::Cell<Link<P>>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    Bounds(depot::Bounds),
    Linked(usize),
    Alias(usize),
}

#[derive(Clone, Copy)]
pub struct Resident<'a, P> {
    ends: &'a ends::Cell<Link<P>>,
    first: &'a Node<P>,
    second: &'a Node<P>,
}

impl<P: Copy> Residents<P> {
    pub const SLOT_SIZE: usize = mem::size_of::<Node<P>>();

    pub fn try_new(count: usize) -> Result<Self, alloc::Error> {
        let block = array::raw::Block::try_new(count, ends::Cell::empty())?;
        Ok(Self {
            rows: array::raw::Fill::new(block).blank(),
        })
    }

    fn idle(&self, index: usize) -> Result<&Node<P>, Conflict> {
        let row = self.rows.get(index).ok_or(Conflict::Bounds(depot::Bounds {
            index,
            capacity: self.rows.len(),
        }))?;
        if row.next.get().is_some() {
            return Err(Conflict::Linked(index));
        }
        Ok(row)
    }

    pub fn try_register(
        &self,
        first: (usize, P),
        second: (usize, P),
    ) -> Result<Resident<'_, P>, Conflict> {
        let node = self.idle(first.0)?;
        if first.0 == second.0 {
            return Err(Conflict::Alias(first.0));
        }
        let pair = Resident {
            ends: self.rows.state(),
            first: node,
            second: self.idle(second.0)?,
        };
        pair.first.owner.set(Some(first.1));
        pair.second.owner.set(Some(second.1));
        Ok(pair)
    }

    pub fn iter(&self) -> impl Iterator<Item = Option<P>> {
        self.rows.iter().map(|node| node.owner.get())
    }

    pub fn pop_front(&self) -> Option<P> {
        let ends = self.rows.state();
        let head = ends.head()?;
        let node = unsafe { head.as_ref() };
        let next = node.next.take().filter(|&next| next != head);
        unsafe { depot::raw::EndsPop::advance(ends, next) };
        node.owner.get()
    }
}

impl<P: Copy + Eq> Resident<'_, P> {
    pub fn try_push<const SECOND: bool>(self, owner: P) -> Result<bool, P> {
        let node = if SECOND { self.second } else { self.first };
        if node.owner.get() != Some(owner) {
            return Err(owner);
        }
        if node.next.get().is_some() {
            return Ok(false);
        }
        let item = NonNull::from(node);
        node.next.set(Some(item));
        let tail = self.ends.back();
        if let Some(previous) = tail {
            unsafe { previous.as_ref() }.next.set(Some(item));
        }
        ends::Cell::push_back(unsafe { depot::raw::Proof::insert(self.ends, item, tail) });
        Ok(true)
    }
}

const _: () = assert!(size_of::<Resident<'static, u64>>() == 3 * size_of::<usize>());
