use crate::depot::{
    array::copy,
    queue::{
        indexed::fifo::{Issued, Member, sealed::issued::View},
        links,
    },
};
use std::slice;

pub struct Batch<
    'a,
    'g,
    T,
    M,
    const Q: usize,
    const N: usize,
    const P: usize,
    const K: usize,
    const R: usize,
> {
    head: Member<'a, T, Q, N, P, R>,
    picks: &'g mut copy::Vec<(links::Index, M), K>,
    next: Option<links::Index>,
}

pub struct Candidate<'a, T, M, const K: usize> {
    value: &'a T,
    index: links::Index,
    picks: &'a mut copy::Vec<(links::Index, M), K>,
}

pub struct Picks<'a, T, M, const Q: usize, const N: usize, const P: usize, const R: usize> {
    rows: &'a mut Issued<T, Q, N, R>,
    picks: &'a [(links::Index, M)],
    detached: usize,
}

pub struct Rows<'a, T, M, const Q: usize, const N: usize, const R: usize> {
    rows: &'a mut Issued<T, Q, N, R>,
    picks: slice::Iter<'a, (links::Index, M)>,
}

impl<
    'a: 'g,
    'g,
    T,
    M: Copy,
    const Q: usize,
    const N: usize,
    const P: usize,
    const K: usize,
    const R: usize,
> Batch<'a, 'g, T, M, Q, N, P, K, R>
{
    pub(super) fn new(
        head: Member<'a, T, Q, N, P, R>,
        picks: &'g mut copy::Vec<(links::Index, M), K>,
        payload: M,
    ) -> Self {
        let node = unsafe { head.rows.node(head.index) };
        let next = node.hooks[P].next_index();
        *picks = copy::Vec::from_one((head.index, payload));
        Self { head, picks, next }
    }

    pub fn candidate(&mut self) -> Option<Candidate<'_, T, M, K>> {
        let index = self.next?;
        let node = unsafe { self.head.rows.node(index) };
        self.next = node.hooks[P].next_index();
        Some(Candidate {
            value: unsafe { node.value.project() },
            index,
            picks: self.picks,
        })
    }

    pub fn count(&self) -> usize {
        self.picks.len()
    }

    pub fn cancel(self) -> Member<'a, T, Q, N, P, R> {
        self.head
    }

    pub fn select(self) -> Picks<'g, T, M, Q, N, P, R> {
        Picks {
            rows: self.head.rows,
            picks: self.picks,
            detached: 0,
        }
    }
}

impl<T, M: Copy, const K: usize> Candidate<'_, T, M, K> {
    pub fn get(&self) -> &T {
        self.value
    }

    pub fn pick(self, payload: M) -> Option<usize> {
        self.picks.vacancy()?.insert((self.index, payload));
        Some(self.picks.len())
    }
}

impl<'a, T, M, const Q: usize, const N: usize, const P: usize, const R: usize>
    Picks<'a, T, M, Q, N, P, R>
{
    pub fn detach(&mut self) -> Option<&mut T> {
        let &(index, _) = self.picks.get(self.detached)?;
        self.detached += 1;
        let hook = &unsafe { self.rows.node(index) }.hooks[P];
        let view = View(&self.rows.issued, P);
        unsafe { self.rows.state()[P].unlink::<false>(&view, index, hook) };
        Some(unsafe { self.rows.node_mut(index).value.project_mut() })
    }

    pub fn first(&self) -> (links::Index, u32) {
        let &(index, _) = unsafe { self.picks.get_unchecked(0) };
        let node = unsafe { self.rows.node(index) };
        (index, node.value.metadata().0)
    }

    pub fn into_rows(self) -> Rows<'a, T, M, Q, N, R> {
        Rows {
            rows: self.rows,
            picks: unsafe { self.picks.get_unchecked(..self.detached) }.iter(),
        }
    }
}

impl<T, M: Copy, const Q: usize, const N: usize, const R: usize> Rows<'_, T, M, Q, N, R> {
    pub fn take(&mut self) -> Option<(links::Index, u32, M, &mut T)> {
        let &(index, payload) = self.picks.next()?;
        let row = &mut unsafe { self.rows.node_mut(index) }.value;
        Some((index, row.metadata().0, payload, unsafe {
            row.project_mut()
        }))
    }
}
