use o3::depot::map::keyed::{Probe, inline::Table};
use std::cell::{Cell, RefCell};

use crate::common::depot::map::Row;

type Store = Table<Row<usize>, Box<[Option<Row<usize>>]>>;

#[derive(Clone, Copy)]
pub struct Scan<'a> {
    hash: u64,
    matches: &'a RefCell<Vec<usize>>,
    visits: &'a Cell<usize>,
}

impl Probe<Row<usize>> for Scan<'_> {
    fn hash(self) -> u64 {
        self.hash
    }

    fn same(self, row: &Row<usize>) -> Option<&Row<usize>> {
        self.visits.set(self.visits.get() + 1);
        if row.key.0 == self.hash {
            self.matches.borrow_mut().push(row.value);
        }
        None
    }
}

impl Scan<'_> {
    pub fn run(table: &Store, hash: u64) -> (Vec<usize>, usize) {
        let matches = RefCell::new(Vec::new());
        let visits = Cell::new(0);
        assert!(
            table
                .get(Scan {
                    hash,
                    matches: &matches,
                    visits: &visits
                })
                .is_none()
        );
        (matches.into_inner(), visits.get())
    }
}
