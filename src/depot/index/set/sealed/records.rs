use crate::{
    alloc,
    depot::{
        self, capacity,
        index::{self, bitmap, set},
    },
};

type Row<'a, const N: usize> = set::Entry<&'a set::State<(), usize, N>, (), usize, N>;

pub struct Pairs<T, const N: usize> {
    values: Box<[T]>,
    members: set::State<(), usize, N>,
}

pub struct Pair<'a, T, const N: usize> {
    owner: &'a Pairs<T, N>,
    first: usize,
}

impl<T, const N: usize> Pairs<T, N> {
    pub fn try_new(pairs: capacity::Count) -> Result<Self, alloc::Error>
    where
        T: Default,
    {
        let count = capacity::Count::new(pairs.raw().checked_mul(2).ok_or(alloc::Overflow)?);
        Ok(Self {
            values: alloc::Global.try_default(count.get())?,
            members: set::State::try_new(count.into(), [bitmap::Fill::Empty; N])?,
        })
    }

    pub fn rev_pair(&self, offset: usize) -> Option<Pair<'_, T, N>> {
        let slots = self.values.len() / 2;
        if offset >= slots {
            return None;
        }
        Some(Pair {
            owner: self,
            first: (slots - 1 - offset) * 2,
        })
    }

    pub fn find(&self, plane: set::Id<N>, start: usize) -> Option<(&T, Row<'_, N>)> {
        let row = self.members.find(plane, index::Ordinal::new(start))?;
        Some(self.project(row))
    }

    pub fn take_from(&self, plane: set::Id<N>, start: usize) -> Option<(&T, Row<'_, N>)> {
        let row = self.members.take_from(plane, index::Ordinal::new(start))?;
        Some(self.project(row.into_entry()))
    }

    fn project<'a>(&'a self, row: Row<'a, N>) -> (&'a T, Row<'a, N>) {
        (unsafe { self.values.get_unchecked(row.index().raw()) }, row)
    }
}

impl<'a, T, const N: usize> Pair<'a, T, N> {
    pub fn entry(&self, second: bool) -> (&'a T, Row<'a, N>) {
        let index = index::Ordinal::new(self.first + usize::from(second));
        let live = unsafe { depot::raw::Proof::initialized((&self.owner.members, index)) };
        self.owner.project(depot::raw::Project::project(live))
    }
}
