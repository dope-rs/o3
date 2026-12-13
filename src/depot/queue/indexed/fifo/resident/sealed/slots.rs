use std::{
    cell::Cell,
    marker::PhantomData,
    mem::{ManuallyDrop, needs_drop},
};

use crate::{
    alloc,
    base::num::bounded,
    depot::{
        capacity,
        queue::indexed::fifo::{
            self,
            resident::{
                Admission, Domain, Installed, Layout, Phase, Select, State,
                sealed::{Entry, FREE, ISSUED, Invariant, ORDINAL, Place, WORK, pairs, recycle},
            },
        },
    },
    mem::slot::{Path, Shape},
};

pub struct Store<D: Domain> {
    pub(super) slots: fifo::raw::Store<(), Place<D>, 2, ()>,
    state: Cell<Option<State>>,
    pub(super) pending: Cell<usize>,
}

pub struct Run<'p, D: Domain, F: 'p>(&'p Store<D>, Invariant<F>);
pub struct Slot<'a, 'p, D: Domain, F: 'p>(&'a Run<'p, D, F>, Entry<'p, D>);
pub struct Reservation<'p, D: Domain>(&'p Store<D>, Entry<'p, D>);
pub struct Ticket<'p, D: Domain, P: Path<D::Shape>>(Entry<'p, D>, Invariant<P>)
where
    P::Value: Layout;
pub struct Terminal<'p, D: Domain, P: Path<D::Shape>>(Ticket<'p, D, P>)
where
    P::Value: Layout;

impl<D: Domain> Store<D> {
    pub fn try_new<const END: u32>(
        count: bounded::raw::NonZeroU32<1, END>,
    ) -> Result<Self, alloc::Error> {
        const {
            assert!(D::LAST == END - 1);
            assert!(D::Shape::WIDTH <= ORDINAL as usize);
        }
        Ok(Self {
            slots: fifo::raw::Store::try_count(capacity::Count::new(count.get()))?,
            state: Cell::new(None),
            pending: Cell::new(0),
        })
    }

    pub fn try_install<F>(&self) -> Result<Run<'_, D, F>, Installed> {
        const {
            assert!(size_of::<Option<F>>() <= size_of::<D::Space>());
            assert!(align_of::<Option<F>>() <= align_of::<D::Space>());
        }
        if self.state.get().is_some() {
            return Err(Installed);
        }
        self.state.set(Some(State::Closed));
        for entry in self.slots.iter() {
            unsafe {
                entry
                    .state()
                    .aux
                    .get()
                    .cast::<Cell<Option<F>>>()
                    .write(Cell::new(None));
                entry.write_back::<FREE, false>(());
            }
        }
        Ok(Run(self, PhantomData))
    }

    pub fn try_reserve(&self) -> Result<Reservation<'_, D>, Admission> {
        if self.state.get() != Some(State::Open) {
            return Err(Admission::Closed);
        }
        let (entry, ()) = self.slots.queue::<FREE>().next().ok_or(Admission::Full)?;
        Ok(Reservation(self, entry))
    }
}

impl<'p, D: Domain, F> Run<'p, D, F> {
    pub fn open(&self) {
        self.0.state.set(Some(State::Open));
    }

    pub fn is_open(&self) -> bool {
        self.0.state.get() == Some(State::Open)
    }

    pub fn close(&self) -> State {
        let previous = self.0.state.replace(Some(State::Closed));
        previous.unwrap_or(State::Closed)
    }

    pub fn pending(&self) -> usize {
        self.0.pending.get()
    }

    pub fn is_empty(&self) -> bool {
        self.0.slots.queue::<WORK>().is_empty()
    }

    pub fn next(&self) -> Option<Slot<'_, 'p, D, F>> {
        Some(Slot(self, self.0.slots.queue::<WORK>().next()?.0))
    }

    pub fn get(&self, index: usize) -> Option<Slot<'_, 'p, D, F>> {
        Some(Slot(self, self.0.slots.get(index)?))
    }

    pub fn iter(&self) -> impl Iterator<Item = Slot<'_, 'p, D, F>> {
        self.0.slots.iter().map(|entry| Slot(self, entry))
    }
}

impl<D: Domain, F> Drop for Run<'_, D, F> {
    fn drop(&mut self) {
        self.close();
        if needs_drop::<F>() {
            for slot in self.iter() {
                drop(slot.aux().take());
            }
        }
    }
}

impl<'p, D: Domain, F> Slot<'_, 'p, D, F> {
    pub fn aux(&self) -> &Cell<Option<F>> {
        unsafe { &*self.1.state().aux.get().cast() }
    }

    pub fn phase(&self) -> Phase {
        self.1.state().phase.get()
    }

    pub fn retry(&self) {
        if self.phase() != Phase::Done {
            self.1.push_if_idle::<WORK>();
        }
    }

    pub fn start(&self) -> Option<Select<'p, D, D::Shape>> {
        let kind = &self.1.state().kind;
        let tag = kind.get();
        if tag == 0 || tag & ISSUED != 0 {
            return None;
        }
        kind.set(tag | ISSUED);
        Some(Select::new(self.0.0, self.1.position(), tag))
    }
}

impl<'p, D: Domain> Reservation<'p, D> {
    pub fn insert<P: Path<D::Shape>>(
        self,
        input: <P::Value as Layout>::Input,
        meta: Option<D::Meta>,
    ) -> Ticket<'p, D, P>
    where
        P::Value: Layout,
    {
        let this = ManuallyDrop::new(self);
        let place = this.1.state();
        unsafe {
            place
                .value
                .get()
                .cast::<<P::Value as Layout>::Input>()
                .write(input)
        };
        place.kind.set(P::INDEX as u8);
        place.phase.set(Phase::Active);
        place.meta.set(meta);
        this.0.pending.set(this.0.pending.get() + 1);
        unsafe { this.1.write_back::<WORK, false>(()) };
        Ticket(this.1.row_ref(), PhantomData)
    }
}

impl<D: Domain> Drop for Reservation<'_, D> {
    fn drop(&mut self) {
        unsafe { self.1.write_back::<FREE, false>(()) }
    }
}

impl<'p, D: Domain, P: Path<D::Shape>> Ticket<'p, D, P>
where
    P::Value: Layout,
{
    fn is_pending<const MARK: bool>(&self, meta: Option<D::Meta>) -> bool {
        let place = self.0.state();
        match place.phase.get() {
            Phase::Done => return false,
            Phase::Active if MARK => {
                place.phase.set(Phase::Marked);
                self.0.push_if_idle::<WORK>();
            }
            _ => {}
        }
        place.meta.set(meta);
        true
    }

    pub fn poll<const MARK: bool>(self, meta: Option<D::Meta>) -> Result<Terminal<'p, D, P>, Self> {
        if self.is_pending::<MARK>(meta) {
            Err(self)
        } else {
            Ok(Terminal(self))
        }
    }

    pub fn poll_slot<const MARK: bool>(
        slot: &mut Option<Self>,
        meta: Option<D::Meta>,
    ) -> Option<Terminal<'p, D, P>> {
        if slot.as_ref()?.is_pending::<MARK>(meta) {
            None
        } else {
            slot.take().map(Terminal)
        }
    }

    fn withdraw(&self) -> <P::Value as Layout>::Output {
        let value = P::Value::withdraw(pairs::End::new(self.0.state()));
        recycle(&self.0);
        value
    }
}

impl<D: Domain, P: Path<D::Shape>> Drop for Ticket<'_, D, P>
where
    P::Value: Layout,
{
    fn drop(&mut self) {
        let place = self.0.state();
        if place.phase.get() == Phase::Done {
            drop(self.withdraw());
        } else {
            place.phase.set(Phase::Detached);
            self.0.push_if_idle::<WORK>();
        }
    }
}

impl<D: Domain, P: Path<D::Shape>> Terminal<'_, D, P>
where
    P::Value: Layout,
{
    pub fn take(self) -> <P::Value as Layout>::Output {
        ManuallyDrop::new(self.0).withdraw()
    }
}
