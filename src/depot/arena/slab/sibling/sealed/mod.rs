use crate::depot::{
    arena::slab::{
        entries, external,
        sibling::{Grant, Ready, Row},
    },
    queue::indexed::fifo,
};

pub(super) mod columns;
pub(super) mod rows;
pub(super) mod shared;
pub(super) mod table;

type Selected<'a, T, G, Tag, const N: usize, C> = (
    external::Occupied<'a, T, G, Tag, entries::Exclusive<true>, N>,
    Row<'a, C>,
);
type Granted<'a, T, G, Tag, const N: usize, C> = Grant<'a, external::Grant<'a, T, G, Tag, N>, C>;
type Columns<I, C> = (fifo::List<(), I>, C);

type Queued<'a, T, G, Tag, const N: usize, I, C> =
    Ready<'a, external::Exclusive<T, G, Tag, N>, Columns<I, C>>;
