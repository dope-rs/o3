use crate::{
    alloc,
    depot::map::{
        Plan,
        keyed::{Rows, Sealed, Store},
    },
};

pub struct Fixed<T, const N: usize, const BY_ITEMS: bool = false> {
    rows: Box<[T]>,
}

impl<T, const N: usize, const BY_ITEMS: bool> Fixed<T, N, BY_ITEMS> {
    const SHAPE: (usize, u32) = if BY_ITEMS {
        let plan = Plan::fixed::<N>();
        (plan.cells(), plan.capacity().raw())
    } else {
        assert!(N.is_power_of_two());
        (N, (N / 2) as u32)
    };

    pub(in crate::depot::map::keyed) fn try_new() -> Result<Self, alloc::Error>
    where
        T: alloc::Blank,
    {
        Ok(Self {
            rows: alloc::Global.try_blank(Self::SHAPE.0)?,
        })
    }
}

impl<T, const N: usize, const BY_ITEMS: bool> Sealed for Fixed<T, N, BY_ITEMS> {}

impl<T, const N: usize, const BY_ITEMS: bool> AsRef<[T]> for Fixed<T, N, BY_ITEMS> {
    fn as_ref(&self) -> &[T] {
        &self.rows
    }
}

impl<T, const N: usize, const BY_ITEMS: bool> AsMut<[T]> for Fixed<T, N, BY_ITEMS> {
    fn as_mut(&mut self) -> &mut [T] {
        &mut self.rows
    }
}

impl<T, const N: usize, const BY_ITEMS: bool> Rows<T> for Fixed<T, N, BY_ITEMS> {
    fn count(&self) -> usize {
        Self::SHAPE.0
    }
}

impl<T, const N: usize, const BY_ITEMS: bool> Store<T> for Fixed<T, N, BY_ITEMS> {
    type Limit = ();

    fn limit((): (), _: usize) -> u32 {
        Self::SHAPE.1
    }
}
