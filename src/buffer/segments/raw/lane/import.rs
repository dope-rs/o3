use crate::{
    buffer::segments,
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem,
};
use std::num::NonZero;

type Admission<'a, 'd, E> = (
    E,
    segments::raw::Totals<()>,
    linked::raw::Reserve<segments::raw::Run<'d>, &'a linked::raw::Store<segments::raw::Run<'d>>>,
);

struct Ready<D, E> {
    target: D,
    edge: E,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<()>,
}

trait Destination<'a, 'd: 'a>: Sized {
    type Edge;
    type Output;

    fn pool(&self) -> &'a segments::raw::Plain<'d>;

    fn left(&self) -> Option<&segments::raw::Bound<'a, segments::raw::Run<'d>>>;

    fn hold(pool: &segments::raw::Plain<'d>) -> Result<Self::Edge, segments::Error>;

    fn try_admit(
        &self,
        added: segments::raw::Totals<()>,
    ) -> Result<Admission<'a, 'd, Self::Edge>, segments::Error> {
        let (total, row) = match self.left() {
            None => (added, added.nodes.get() > 1),
            Some(left) => (
                left.totals().try_join(added)?,
                matches!(left.state, segments::raw::Occupied::Single(_)),
            ),
        };
        let pool = self.pool();
        let nodes = capacity::Count::new(added.nodes.get());
        pool.admit(nodes, row)?;
        let edge = Self::hold(pool)?;
        let reserve = unsafe { linked::raw::Reserve::new(&pool.nodes, nodes) };
        Ok((edge, total, reserve))
    }

    fn install(input: Ready<Self, Self::Edge>) -> Self::Output;
}

struct Existing<'a, 'd> {
    key: &'a mut segments::raw::Live,
    old: segments::raw::Bound<'a, segments::raw::Run<'d>>,
}

impl<'a, 'd> From<&'a mut segments::raw::Held<segments::raw::Run<'d>>> for Existing<'a, 'd> {
    fn from(held: &'a mut segments::raw::Held<segments::raw::Run<'d>>) -> Self {
        let old = segments::raw::Bound {
            root: &held.root,
            state: held.key.decode(),
        };
        Self {
            key: &mut held.key,
            old,
        }
    }
}

impl<'a, 'd: 'a> Destination<'a, 'd> for Existing<'a, 'd> {
    type Edge = ();
    type Output = ();

    fn pool(&self) -> &'a segments::raw::Plain<'d> {
        self.old.root
    }

    fn left(&self) -> Option<&segments::raw::Bound<'a, segments::raw::Run<'d>>> {
        Some(&self.old)
    }

    fn hold(_: &segments::raw::Plain<'d>) -> Result<(), segments::Error> {
        Ok(())
    }

    fn install(input: Ready<Self, Self::Edge>) {
        let Ready {
            target,
            incoming,
            total,
            edge: (),
        } = input;
        unsafe { super::append_links::<_, _, false>(target.old, target.key, incoming, total) }
    }
}

struct Fresh<'a, 'd>(&'a segments::raw::Plain<'d>);

impl<'a, 'd: 'a> Destination<'a, 'd> for Fresh<'a, 'd> {
    type Edge = mem::raw::Owner<segments::raw::Plain<'d>>;
    type Output = (Self::Edge, segments::raw::Live);

    fn pool(&self) -> &'a segments::raw::Plain<'d> {
        self.0
    }

    fn left(&self) -> Option<&segments::raw::Bound<'a, segments::raw::Run<'d>>> {
        None
    }

    fn hold(pool: &segments::raw::Plain<'d>) -> Result<Self::Edge, segments::Error> {
        pool.try_hold().map_err(segments::Error::Retain)
    }

    fn install(input: Ready<Self, Self::Edge>) -> Self::Output {
        let Ready {
            target,
            edge,
            incoming,
            total,
        } = input;
        (edge, unsafe { super::fresh(target.0, incoming, total) })
    }
}

pub(in crate::buffer::segments::raw) struct Import<'s, 'd> {
    origin: Existing<'s, 'd>,
    prefix: Option<NonZero<usize>>,
}

impl<'d> Import<'_, 'd> {
    pub(in crate::buffer::segments::raw) fn try_move(
        source: &mut segments::raw::Retained<'d>,
        target: &mut segments::raw::Retained<'d, true>,
        first: &segments::raw::Inbox<'d>,
        limit: NonZero<usize>,
    ) -> Result<usize, segments::Error> {
        let Some(held) = &mut source.held else {
            return Ok(0);
        };
        let origin = Existing::from(held);
        let whole = origin.old.len();
        let prefix = (limit < whole).then_some(limit);
        let import = Import { origin, prefix };
        match &mut target.held {
            Some(existing) => import.transfer(Existing::from(existing))?,
            vacant @ None => {
                let (root, key) = import.transfer(Fresh(&first.0))?;
                *vacant = Some(segments::raw::Held { root, key });
            }
        }
        if let Some(amount) = prefix {
            Ok(amount.get())
        } else {
            drop(source.held.take().map(segments::raw::Held::into_parts));
            Ok(whole.get())
        }
    }

    fn transfer<'a, D: Destination<'a, 'd>>(self, target: D) -> Result<D::Output, segments::Error>
    where
        'd: 'a,
    {
        let Existing {
            key: source,
            old: right,
        } = self.origin;
        let input = right.root;
        let (edge, incoming, total) = match self.prefix {
            None => {
                let (edge, total, reserve) = target.try_admit(right.totals())?;
                let moved = unsafe { reserve.move_from(&input.nodes, right.detach(source)) };
                (edge, moved, total)
            }
            Some(amount) => {
                let proper = segments::raw::Proper {
                    source: right,
                    amount,
                };
                let (selected, []) = unsafe { segments::raw::Selection::new::<0>(proper) };
                let cut = selected
                    .boundary
                    .map(segments::raw::Boundary::retain)
                    .transpose()?;
                let (edge, total, reserve) = target.try_admit(selected.prefix.total)?;
                let moved = unsafe { selected.prefix.transfer(input, source, reserve, cut) };
                (edge, moved, total)
            }
        };
        Ok(D::install(Ready {
            target,
            edge,
            incoming,
            total,
        }))
    }
}
