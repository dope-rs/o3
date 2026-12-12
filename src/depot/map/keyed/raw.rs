use crate::depot::map::keyed::{Cell, Cells, Probe, Store, inline::Occupied};

pub trait Adopt: Sized {
    type Cells;

    /// # Safety
    /// The cell count is a non-zero power of two.
    unsafe fn adopt(self) -> Self::Cells;
}

pub trait Locate<C> {
    /// # Safety
    /// A cell matching `key` is present.
    unsafe fn locate<Q: Probe<C>>(&mut self, key: Q) -> Occupied<'_, C, ()>;
}

impl<'s, C> Adopt for &'s [Option<C>] {
    type Cells = Cells<&'s [Option<C>]>;

    unsafe fn adopt(self) -> Cells<&'s [Option<C>]> {
        Cells { rows: self }
    }
}

impl<'s, C> Adopt for &'s mut [Option<C>] {
    type Cells = Cells<&'s mut [Option<C>]>;

    unsafe fn adopt(self) -> Cells<&'s mut [Option<C>]> {
        Cells { rows: self }
    }
}

impl<C: Cell, S: Store<Option<C>>> Locate<C> for Cells<S> {
    unsafe fn locate<Q: Probe<C>>(&mut self, key: Q) -> Occupied<'_, C, ()> {
        Cells::locate(self, key)
    }
}
