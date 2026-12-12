use std::{iter, mem, ops, ptr};

use crate::{
    base::cell::region,
    depot::{
        array,
        queue::{
            group::{
                self,
                sealed::{entry, trees},
            },
            links,
        },
    },
    mem::slot,
};

type Step<'f, S, P, Q, X> = ops::ControlFlow<Cursor<'f, S, P>, (X, Cursor<'f, S, Q>)>;

type Head<'f, S, A, T, const K: usize, const R: usize> = Step<'f, S, Full, Seat<K, R>, (A, T)>;

type Tail<'f, S, T, const K: usize, const R: usize> = Step<'f, S, Open<K>, Seat<K, R>, T>;

pub struct Fill<
    's,
    'a,
    V,
    A,
    T,
    B,
    I: region::Brand,
    const LANES: usize,
    const K: usize,
    const R: usize,
> {
    owner: slot::Occupied<'s, group::Entry<'a, V, LANES, K, R>, B>,
    heads: mem::ManuallyDrop<[(A, T); K]>,
    tails: mem::ManuallyDrop<[[T; R]; K]>,
    token: region::Token<I>,
}

pub trait Phase<S> {
    fn release(&self, state: &mut S);
}

#[must_use = "dropping a cursor releases its filled places and its reservation"]
pub struct Cursor<'f, S, P: Phase<S>> {
    state: slot::Occupied<'f, S>,
    phase: P,
}

#[derive(Debug)]
pub struct Open<const K: usize>(array::Len<K>);

#[derive(Debug)]
pub struct Run<const K: usize, const R: usize> {
    run: array::Vacancy<K>,
    owner: links::Index,
    next: Option<array::Vacancy<R>>,
}

#[derive(Debug)]
pub struct Seat<const K: usize, const R: usize> {
    run: array::Vacancy<K>,
    owner: links::Index,
    index: links::Index,
    next: Option<array::Vacancy<R>>,
}

pub struct Lent<'f, const K: usize, const R: usize> {
    run: array::Vacancy<K>,
    owner: links::Index,
    links: slot::Vacant<'f, group::Links>,
    next: Option<array::Vacancy<R>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Full;

fn take<X, const N: usize>(values: &mut [X; N], at: &array::Vacancy<N>) -> X {
    unsafe { ptr::read(at.get_mut(values)) }
}

fn cell<const K: usize, const R: usize>(
    run: &array::Vacancy<K>,
    next: &Option<array::Vacancy<R>>,
) -> usize {
    let within = match next {
        Some(next) => next.index(),
        None => R,
    };
    run.index() * (R + 1) + within
}

impl<S, P: Phase<S>> Drop for Cursor<'_, S, P> {
    fn drop(&mut self) {
        self.phase.release(self.state.get_mut());
    }
}

impl<'f, S, P: Phase<S>> Cursor<'f, S, P> {
    fn into_parts(self) -> (slot::Occupied<'f, S>, P) {
        let this = mem::ManuallyDrop::new(self);
        unsafe { (ptr::read(&this.state), ptr::read(&this.phase)) }
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for Open<K>
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let done = self.0.get() * (R + 1);
        state.unwind(done, done);
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for Seat<K, R>
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let filled = cell(&self.run, &self.next);
        state.unwind(filled + 1, filled);
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for Lent<'_, K, R>
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let filled = cell(&self.run, &self.next);
        state.unwind(filled + 1, filled);
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for Run<K, R>
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let done = cell(&self.run, &self.next) + 1;
        state.unwind(done, done);
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for Full
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let done = K * (R + 1);
        state.unwind(done, done);
    }
}

impl<'s, 'a, V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Fill<'s, 'a, V, A, T, B, I, LANES, K, R>
{
    pub fn new_in<'f>(
        owner: slot::Occupied<'s, group::Entry<'a, V, LANES, K, R>, B>,
        out: slot::Vacant<'f, Self>,
        token: region::Token<I>,
        heads: [(A, T); K],
        tails: [[T; R]; K],
    ) -> Cursor<'f, Self, Open<K>> {
        Cursor {
            state: out.insert(Fill {
                owner,
                heads: mem::ManuallyDrop::new(heads),
                tails: mem::ManuallyDrop::new(tails),
                token,
            }),
            phase: Open(array::Len::ZERO),
        }
    }

    fn place<'f>(
        &mut self,
        index: links::Index,
    ) -> (slot::Vacant<'f, V, I>, slot::Vacant<'f, group::Links>)
    where
        Self: 'f,
    {
        let entry = self.owner.get_mut();
        let row = ptr::from_mut(entry::seat(&mut entry.ledger.entries, index));
        let (value, links) = unsafe {
            let row = row.cast::<group::Stored<V>>();
            (
                slot::raw::Adopt::vacant(ptr::addr_of_mut!((*row).0)),
                slot::raw::Adopt::vacant(ptr::addr_of_mut!((*row).1)),
            )
        };
        (value.brand(&self.token), links)
    }

    fn unwind(&mut self, read: usize, filled: usize) {
        let entry = self.owner.get_mut();
        let mut left = filled;
        for (head, tail) in entry.heads.iter().zip(&entry.tails) {
            for &index in iter::once(head).chain(tail).take(left) {
                unsafe { entry::seat(&mut entry.ledger.entries, index).assume_init_drop() };
                left -= 1;
            }
        }
        let mut at = 0;
        let mut runs = array::Len::<K>::ZERO;
        while let Some(run) = runs.vacancy() {
            if at >= read {
                drop(take(&mut self.heads, &run));
            }
            at += 1;
            let mut cells = array::Len::<R>::ZERO;
            while let Some(cell) = cells.vacancy() {
                if at >= read {
                    drop(take(run.get_mut(&mut self.tails), &cell));
                }
                at += 1;
                cells = cell.commit();
            }
            runs = run.commit();
        }
    }
}

impl<'f, 's, 'a, V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Open<K>>
{
    pub fn next(self) -> Head<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, A, T, K, R> {
        let (mut state, Open(runs)) = self.into_parts();
        let Some(run) = runs.vacancy() else {
            return ops::ControlFlow::Break(Cursor { state, phase: Full });
        };
        let fill = state.get_mut();
        let head = take(&mut fill.heads, &run);
        let entry = fill.owner.get_mut();
        let owner = run.get_mut(&mut entry.bindings).node();
        let index = *run.get_mut(&mut entry.heads);
        let phase = Seat {
            run,
            owner,
            index,
            next: array::Len::ZERO.vacancy(),
        };
        ops::ControlFlow::Continue((head, Cursor { state, phase }))
    }
}

impl<'f, 's, 'a, V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Run<K, R>>
{
    pub fn next(self) -> Tail<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, T, K, R> {
        let (mut state, Run { run, owner, next }) = self.into_parts();
        let Some(cell) = next else {
            let phase = Open(run.commit());
            return ops::ControlFlow::Break(Cursor { state, phase });
        };
        let fill = state.get_mut();
        let value = take(run.get_mut(&mut fill.tails), &cell);
        let index = *cell.get_mut(run.get_mut(&mut fill.owner.get_mut().tails));
        let phase = Seat {
            run,
            owner,
            index,
            next: cell.commit().vacancy(),
        };
        ops::ControlFlow::Continue((value, Cursor { state, phase }))
    }
}

type Loan<'f, S, V, I, const K: usize, const R: usize> =
    (slot::Vacant<'f, V, I>, Cursor<'f, S, Lent<'f, K, R>>);

impl<'f, 's, 'a, V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Seat<K, R>>
{
    pub fn vacant(self) -> Loan<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, V, I, K, R> {
        let (mut state, seat) = self.into_parts();
        let Seat {
            run,
            owner,
            index,
            next,
        } = seat;
        let (place, links) = state.get_mut().place(index);
        let phase = Lent {
            run,
            owner,
            links,
            next,
        };
        (place, Cursor { state, phase })
    }
}

impl<'f, 's, 'a, V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Lent<'f, K, R>>
{
    pub fn insert(
        self,
        value: slot::Occupied<'f, V, I>,
    ) -> Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Run<K, R>> {
        let (mut state, lent) = self.into_parts();
        let Lent {
            run,
            owner,
            links,
            next,
        } = lent;
        let entry = state.get_mut().owner.get_mut();
        let link = match &next {
            Some(cell) => Some(*cell.get_mut(run.get_mut(&mut entry.tails))),
            None => None,
        };
        mem::forget(value);
        mem::forget(links.insert(group::Links {
            owner: trees::Node::new(owner),
            next: link.map(trees::Node::new),
        }));
        let phase = Run { run, owner, next };
        Cursor { state, phase }
    }
}

impl<V, A, T, B, I: region::Brand, const LANES: usize, const K: usize, const R: usize>
    Cursor<'_, Fill<'_, '_, V, A, T, B, I, LANES, K, R>, Full>
{
    pub fn publish(self) {
        let (state, Full) = self.into_parts();
        state.detach().owner.get_mut().link();
    }
}

const _: () = {
    assert!(
        size_of::<Cursor<'_, Fill<'_, '_, u64, (), u64, (), region::Identity<'_>, 2, 1, 0>, Full>>()
            == size_of::<usize>()
    );
    assert!(
        size_of::<Fill<'_, '_, u64, (), u64, (), region::Identity<'_>, 2, 1, 0>>()
            == 2 * size_of::<usize>()
    );
};
