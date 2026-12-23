use crate::data::{line, map::counts};
use std::{cell, rc};

/// a place among those that hold the same key, free again at its end
///
/// ```
/// use o3::{data::map::Counts, proof::range::Fitted};
/// use std::{hash::RandomState, num::NonZeroU32};
///
/// let mut counts = Counts::new(RandomState::new(), Fitted::fixed::<8>(), NonZeroU32::MIN)?;
/// let first = counts.take("peer");
/// assert!(first.is_ok() && counts.take("peer").is_err());
/// drop(first);
/// assert!(counts.take("peer").is_ok());
/// # Ok::<(), o3::store::layout::Starved>(())
/// ```
#[must_use]
pub struct Permit<K> {
    pub(super) table: rc::Rc<cell::RefCell<counts::Table<K>>>,
    pub(super) row: line::Key<counts::Shared<K>>,
}

impl<K> Drop for Permit<K> {
    fn drop(&mut self) {
        self.table.borrow_mut().release(self.row);
    }
}

const _: () = assert!(size_of::<Option<Permit<u64>>>() == 16);
