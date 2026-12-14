use o3::depot::map::keyed::{Probe, inline::Table};
use std::cell::{Cell, RefCell};

use crate::common::depot::map::Row;

type Store = Table<Row<usize>, Box<[Option<Row<usize>>]>>;

pub struct Scan<I> {
    hash: u64,
    expected: RefCell<I>,
    visits: Cell<usize>,
}

impl<I: Iterator<Item = usize>> Probe<Row<usize>> for &Scan<I> {
    fn hash(self) -> u64 {
        self.hash
    }

    fn same(self, row: &Row<usize>) -> Option<&Row<usize>> {
        self.visits.set(self.visits.get() + 1);
        if row.key.0 == self.hash {
            assert_eq!(self.expected.borrow_mut().next(), Some(row.value));
        }
        None
    }
}

impl<I: Iterator<Item = usize>> Scan<I> {
    pub fn run(table: &Store, hash: u64, expected: I) -> usize {
        let mut scan = Self {
            hash,
            expected: RefCell::new(expected),
            visits: Cell::new(0),
        };
        assert!(table.get(&scan).is_none());
        assert_eq!(scan.expected.get_mut().next(), None);
        scan.visits.get()
    }
}
