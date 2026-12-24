use crate::{
    data::map,
    store::{slot, vector},
};

/// a row that was found, read where it lies and then taken out without another search
///
/// ```
/// use o3::{data::map::{Chart, Coded, Entry}, proof::range::Fitted};
///
/// #[derive(Eq, PartialEq)]
/// struct Id(u64);
/// impl Coded for Id {
///     fn code(&self) -> u64 {
///         self.0
///     }
/// }
/// let mut chart = Chart::new(Fitted::fixed::<8>())?;
/// if let Ok(Entry::Vacant(row)) = chart.entry(Id(7)) {
///     row.insert("seven");
/// }
/// let mut row = chart.find(&Id(7)).expect("a row");
/// assert_eq!(*row.get(), "seven");
/// assert_eq!(row.take().1, "seven");
/// assert!(chart.find(&Id(7)).is_none());
/// # Ok::<(), o3::store::layout::Starved>(())
/// ```
pub struct Occupied<'a, K, V> {
    pub(super) site: slot::Occupied<'a, (K, V)>,
    pub(super) trail: vector::Trail<'a, (K, V)>,
    pub(super) live: &'a mut u32,
    pub(super) at: usize,
    pub(super) mask: usize,
}

impl<K, V> Occupied<'_, K, V> {
    pub(super) fn key(&mut self) -> &K {
        &self.site.get_mut().0
    }

    pub fn get(&mut self) -> &mut V {
        &mut self.site.get_mut().1
    }
}

impl<K: map::Coded, V> Occupied<'_, K, V> {
    pub fn take(self) -> (K, V) {
        use crate::store::slot::Evict;
        *self.live -= 1;
        let Evict { value, mut place } = self.site.take();
        let (mut hole, mut at) = (self.at, self.at);
        for cell in self.trail {
            use crate::store::slot::Entry;
            let Entry::Occupied(mut full) = Entry::at(cell) else {
                break;
            };
            at = at.wrapping_add(1);
            let home = full.get_mut().0.code() as usize;
            if hole.wrapping_sub(home) & self.mask < at.wrapping_sub(home) & self.mask {
                let moved = full.take();
                place.insert(moved.value);
                place = moved.place;
                hole = at;
            }
        }
        value
    }
}
