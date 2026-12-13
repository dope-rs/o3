use std::borrow::{Borrow, BorrowMut};

use crate::{
    depot::map::ledger::{
        Access, Capacity, Format, Pending, Staged, Table,
        sealed::{
            modes::Sealed,
            stages::{Active, Window},
        },
    },
    mem::Rejected,
};

pub struct Session<F: Format<Mode = Staged>, R, A> {
    table: Table<F>,
    phase: Result<A, R>,
}

pub struct Idle<'a, F: Format<Mode = Staged>, R, A>(&'a mut Session<F, R, A>);
pub struct Open<'a, F: Format<Mode = Staged>, R, A>(&'a mut Session<F, R, A>);

type View<'a, F, R, A> = Result<(A, Active<Open<'a, F, R, A>>), (R, Idle<'a, F, R, A>)>;

impl<F: Format<Mode = Staged>, R, A> Session<F, R, A> {
    pub fn new(table: Table<F>, ready: R) -> Self {
        Self {
            table,
            phase: Err(ready),
        }
    }

    pub fn reset(&mut self, ready: R) {
        self.phase = Err(ready);
    }

    pub fn table(&self) -> &Table<F> {
        &self.table
    }

    pub fn writing(&mut self) -> Option<(&mut A, Window<'_, F>)> {
        Some((self.phase.as_mut().ok()?, Window(&mut self.table)))
    }

    pub fn view(&mut self) -> View<'_, F, R, A>
    where
        R: Copy,
        A: Copy,
    {
        match self.phase {
            Ok(active) => Ok((active, Active(Open(self)))),
            Err(ready) => Err((ready, Idle(self))),
        }
    }
}

impl<'a, F: Format<Mode = Staged>, R, A> Idle<'a, F, R, A> {
    pub fn table(&self) -> &Table<F> {
        self.0.table()
    }

    pub fn table_mut(&mut self) -> &mut Table<F> {
        &mut self.0.table
    }

    pub fn pending(self, ready: R) {
        self.0.reset(ready);
    }

    pub fn try_begin(self) -> Result<Active<Open<'a, F, R, A>>, Capacity> {
        Active::try_begin(Open(self.0)).map_err(Rejected::discard)
    }
}

impl<F: Format<Mode = Staged>, R, A> Sealed for Open<'_, F, R, A> {}

impl<F: Format<Mode = Staged>, R, A> Access for Open<'_, F, R, A> {
    type Format = F;
}

impl<F: Format<Mode = Staged>, R, A> Borrow<Table<F>> for Open<'_, F, R, A> {
    fn borrow(&self) -> &Table<F> {
        self.0.table()
    }
}

impl<F: Format<Mode = Staged>, R, A> BorrowMut<Table<F>> for Open<'_, F, R, A> {
    fn borrow_mut(&mut self) -> &mut Table<F> {
        &mut self.0.table
    }
}

impl<F: Format<Mode = Staged>, R, A> Active<Open<'_, F, R, A>> {
    pub fn publish(self, flags: u8, ready: R) {
        let Open(owner) = self.0;
        Pending::commit(&mut owner.table, flags);
        owner.reset(ready);
    }

    pub fn resume(self, active: A) {
        let Open(owner) = self.0;
        owner.phase = Ok(active);
    }
}
