use std::{cell, mem::MaybeUninit, num::NonZero, ops};

use crate::{
    alloc::{self, array},
    base::cell::region,
    depot::{self, arena::linked::fifo::ends, queue::pool::fair::credit},
};

pub(super) mod cursor;
pub(super) mod draft;
pub(super) mod front;
pub(super) mod owners;
pub(super) mod pairs;
pub(super) mod places;
use owners::{Ends, Lane};

type Index = NonZero<u32>;
type Token<'d> = region::Token<region::Identity<'d>>;
type Cells<'d> = region::Cells<region::Identity<'d>>;
type Ready<'d, W> = credit::WaitList<'d, W, credit::Accounts<Ends>>;

struct Node<T, K, L: Copy> {
    value: MaybeUninit<(T, K)>,
    wire: MaybeUninit<L>,
    resident: MaybeUninit<u32>,
    next: Option<Index>,
    left: Option<L>,
}

impl<T, K, L: Copy> Node<T, K, L> {
    fn publish(&mut self, wire: L, resident: u32) {
        self.wire.write(wire);
        self.resident.write(resident);
        self.next = None;
        self.left = Some(wire);
    }

    fn retire(&mut self) -> (Option<Index>, u32) {
        self.left = None;
        (self.next, unsafe { self.resident.assume_init() })
    }
}

impl<T, K, L: Copy> Drop for Node<T, K, L> {
    fn drop(&mut self) {
        if self.left.is_some() {
            unsafe { self.value.assume_init_drop() };
        }
    }
}

struct Rows<'d, T, K, L: Copy> {
    nodes: Box<[cell::UnsafeCell<Node<T, K, L>>]>,
    free: cell::Cell<Option<Index>>,
    _brand: region::Identity<'d>,
}

impl<'d, T, K, L: Copy> Rows<'d, T, K, L> {
    fn try_new(token: &Token<'d>, len: u32) -> Result<Self, alloc::Error> {
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(len as usize, ())?);
        let nodes = loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    let next = vacant.index() as u32 + 1;
                    let link = if next < len {
                        Some(Index::MIN.saturating_add(next))
                    } else {
                        None
                    };
                    vacant.insert(cell::UnsafeCell::new(Node {
                        value: MaybeUninit::uninit(),
                        wire: MaybeUninit::uninit(),
                        resident: MaybeUninit::uninit(),
                        next: link,
                        left: None,
                    }))
                }
                ops::ControlFlow::Break(block) => break block.into_boxed(),
            };
        };
        Ok(Self {
            nodes,
            free: cell::Cell::new((len != 0).then_some(Index::MIN)),
            _brand: token.proof(),
        })
    }

    fn ptr(&self, index: Index) -> *mut Node<T, K, L> {
        unsafe { self.nodes.get_unchecked(index.get() as usize - 1) }.get()
    }

    fn cell<'t>(&'t self, _: &'t mut Cells<'d>, index: Index) -> &'t mut Node<T, K, L> {
        unsafe { &mut *self.ptr(index) }
    }

    fn take<'t>(&'t self, cells: &'t mut Cells<'d>, index: Index) -> &'t mut Node<T, K, L> {
        let node = self.cell(cells, index);
        self.free.set(node.next);
        node
    }

    fn append(&self, cells: &mut Cells<'d>, links: &Ends, first: Index, last: Option<Index>) {
        let previous = links.0.back();
        if let Some(previous) = previous {
            self.cell(cells, previous).next = Some(first);
        }
        unsafe {
            ends::Cell::append(depot::raw::Proof::join(
                &links.0,
                Some(first),
                last,
                previous,
            ))
        };
    }

    fn recycle(&self, node: &mut Node<T, K, L>, index: Index) {
        node.next = self.free.replace(Some(index));
    }
}

const _: () = assert!(usize::BITS >= u32::BITS);
