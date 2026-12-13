use std::{iter, marker, mem, ops, ptr};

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
    mem::{Lease, Return, lease, slot},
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
    I: region::Sealed,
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
pub struct Cursor<'f, S, P: Phase<S>>(Lease<Held<'f, S, P>, lease::Open>);

struct Held<'f, S, P>(slot::Occupied<'f, S>, marker::PhantomData<P>);

#[derive(Debug)]
pub struct Open<const K: usize>(array::Len<K>);

#[derive(Debug)]
pub struct Run<const K: usize, const R: usize> {
    run: array::Vacancy<K>,
    owner: links::Index,
    next: Option<array::Vacancy<R>>,
}

#[derive(Debug)]
pub struct Seat<const K: usize, const R: usize>(Run<K, R>, links::Index);

pub struct Lent<'f, const K: usize, const R: usize>(Run<K, R>, slot::Vacant<'f, group::Links>);

#[derive(Clone, Copy, Debug)]
pub struct Full;

fn take<X, const N: usize>(values: &mut [X; N], at: &array::Vacancy<N>) -> X {
    unsafe { ptr::read(at.get_mut(values)) }
}

impl<const K: usize, const R: usize> Run<K, R> {
    fn pending(&self) -> (usize, usize) {
        let within = match &self.next {
            Some(next) => next.index(),
            None => R,
        };
        let filled = self.run.index() * (R + 1) + within;
        (filled + 1, filled)
    }
}

impl<S, P: Phase<S>> Return for Held<'_, S, P> {
    type Item = P;

    fn return_item(mut self, phase: P) {
        phase.release(self.0.get_mut());
    }
}

impl<'f, S, P: Phase<S>> Cursor<'f, S, P> {
    fn new(state: slot::Occupied<'f, S>, phase: P) -> Self {
        Self(Lease::open(Held(state, marker::PhantomData), phase))
    }

    fn into_parts(self) -> (slot::Occupied<'f, S>, P) {
        let (Held(state, _), phase) = self.0.into_parts();
        (state, phase)
    }
}

trait Progress<const K: usize, const R: usize> {
    fn counts(&self) -> (usize, usize);
}

impl<const K: usize, const R: usize> Progress<K, R> for Open<K> {
    fn counts(&self) -> (usize, usize) {
        let done = self.0.get() * (R + 1);
        (done, done)
    }
}

impl<const K: usize, const R: usize> Progress<K, R> for Seat<K, R> {
    fn counts(&self) -> (usize, usize) {
        self.0.pending()
    }
}

impl<const K: usize, const R: usize> Progress<K, R> for Lent<'_, K, R> {
    fn counts(&self) -> (usize, usize) {
        self.0.pending()
    }
}

impl<const K: usize, const R: usize> Progress<K, R> for Run<K, R> {
    fn counts(&self) -> (usize, usize) {
        let (done, _) = self.pending();
        (done, done)
    }
}

impl<const K: usize, const R: usize> Progress<K, R> for Full {
    fn counts(&self) -> (usize, usize) {
        let done = K * (R + 1);
        (done, done)
    }
}

impl<V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize, P>
    Phase<Fill<'_, '_, V, A, T, B, I, LANES, K, R>> for P
where
    P: Progress<K, R>,
{
    fn release(&self, state: &mut Fill<'_, '_, V, A, T, B, I, LANES, K, R>) {
        let (read, filled) = self.counts();
        state.unwind(read, filled);
    }
}

impl<'s, 'a, V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Fill<'s, 'a, V, A, T, B, I, LANES, K, R>
{
    pub fn new_in<'f>(
        owner: slot::Occupied<'s, group::Entry<'a, V, LANES, K, R>, B>,
        out: slot::Vacant<'f, Self>,
        token: region::Token<I>,
        heads: [(A, T); K],
        tails: [[T; R]; K],
    ) -> Cursor<'f, Self, Open<K>> {
        let state = out.insert(Fill {
            owner,
            heads: mem::ManuallyDrop::new(heads),
            tails: mem::ManuallyDrop::new(tails),
            token,
        });
        Cursor::new(state, Open(array::Len::ZERO))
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

impl<'f, 's, 'a, V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Open<K>>
{
    pub fn next(self) -> Head<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, A, T, K, R> {
        let (mut state, Open(runs)) = self.into_parts();
        let Some(run) = runs.vacancy() else {
            return ops::ControlFlow::Break(Cursor::new(state, Full));
        };
        let fill = state.get_mut();
        let head = take(&mut fill.heads, &run);
        let entry = fill.owner.get_mut();
        let owner = run.get_mut(&mut entry.bindings).node();
        let index = *run.get_mut(&mut entry.heads);
        let current = Run {
            run,
            owner,
            next: array::Len::ZERO.vacancy(),
        };
        ops::ControlFlow::Continue((head, Cursor::new(state, Seat(current, index))))
    }
}

impl<'f, 's, 'a, V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Run<K, R>>
{
    pub fn next(self) -> Tail<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, T, K, R> {
        let (mut state, Run { run, owner, next }) = self.into_parts();
        let Some(cell) = next else {
            return ops::ControlFlow::Break(Cursor::new(state, Open(run.commit())));
        };
        let fill = state.get_mut();
        let value = take(run.get_mut(&mut fill.tails), &cell);
        let index = *cell.get_mut(run.get_mut(&mut fill.owner.get_mut().tails));
        let current = Run {
            run,
            owner,
            next: cell.commit().vacancy(),
        };
        ops::ControlFlow::Continue((value, Cursor::new(state, Seat(current, index))))
    }
}

type Loan<'f, S, V, I, const K: usize, const R: usize> =
    (slot::Vacant<'f, V, I>, Cursor<'f, S, Lent<'f, K, R>>);

impl<'f, 's, 'a, V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Seat<K, R>>
{
    pub fn vacant(self) -> Loan<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, V, I, K, R> {
        let (mut state, Seat(current, index)) = self.into_parts();
        let fill = state.get_mut();
        let entry = fill.owner.get_mut();
        let row = ptr::from_mut(entry::seat(&mut entry.ledger.entries, index));
        let pair = unsafe { slot::raw::Guard::vacant(row.cast::<group::Stored<V>>()) };
        let (value, links) = slot::raw::fields(pair);
        let place = value.brand(&fill.token);
        (place, Cursor::new(state, Lent(current, links)))
    }
}

impl<'f, 's, 'a, V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Lent<'f, K, R>>
{
    pub fn insert(
        self,
        value: slot::Occupied<'f, V, I>,
    ) -> Cursor<'f, Fill<'s, 'a, V, A, T, B, I, LANES, K, R>, Run<K, R>> {
        let (mut state, Lent(current, links)) = self.into_parts();
        let entry = state.get_mut().owner.get_mut();
        let link = match &current.next {
            Some(cell) => Some(*cell.get_mut(current.run.get_mut(&mut entry.tails))),
            None => None,
        };
        mem::forget(value);
        mem::forget(links.insert(group::Links {
            owner: trees::Node::new(current.owner),
            next: link.map(trees::Node::new),
        }));
        Cursor::new(state, current)
    }
}

impl<V, A, T, B, I: region::Sealed, const LANES: usize, const K: usize, const R: usize>
    Cursor<'_, Fill<'_, '_, V, A, T, B, I, LANES, K, R>, Full>
{
    pub fn publish(self) {
        let (state, Full) = self.into_parts();
        state.detach().owner.get_mut().link();
    }
}

const _: () = {
    type State<'a> = Fill<'a, 'a, u64, (), u64, (), region::Identity<'a>, 2, 1, 0>;
    assert!(size_of::<Cursor<'_, State<'_>, Full>>() == size_of::<usize>());
    assert!(size_of::<State<'_>>() == 2 * size_of::<usize>());
};
