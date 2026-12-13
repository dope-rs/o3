use crate::{
    alloc,
    depot::{
        self,
        array::{self, Index},
        capacity,
        queue::{indexed::planes::groups::Buckets, links, tagged},
    },
};
use std::array::from_fn;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupError {
    Rows(alloc::Error),
    Heads(alloc::Error),
}

pub(super) struct Groups<const R: usize>(pub(super) Box<[links::raw::List]>);

impl<const R: usize> Groups<R> {
    const WIDTH: usize = R.next_power_of_two();

    pub(super) fn join(row: links::Index, ordinal: usize) -> usize {
        row.get().wrapping_mul(Self::WIDTH) | ordinal
    }

    pub(super) fn fields(index: links::Index) -> [tagged::raw::Hook; R] {
        from_fn(|ordinal| tagged::raw::Hook::new(links::Index::ordinal(Self::join(index, ordinal))))
    }

    pub(super) fn try_new<const M: usize, const MAX: usize>(
        count: capacity::Limit<MAX>,
    ) -> Result<Self, alloc::Error> {
        const {
            assert!(R != 0 && R <= u8::MAX as usize);
            let lanes = <Buckets<capacity::Limit<MAX>, M> as depot::raw::Count>::MAX;
            assert!(
                capacity::Limit::<MAX>::MAX as u64 * Self::WIDTH as u64 + lanes as u64 <= 1 << 32
            );
        }
        let lanes = Buckets::<_, M>::new(count);
        Ok(Self(alloc::Global.try_blank(lanes.get().get() as usize)?))
    }

    pub(super) fn lane(&self, hash: u64) -> links::Index {
        unsafe { links::Index::new_usize(hash as usize & (self.0.len() - 1)) }
    }

    pub(super) unsafe fn split(index: links::Index) -> (links::Index, Index<R>) {
        let row = unsafe { links::Index::new_usize(index.get() / Self::WIDTH) };
        let ordinal = index.get() % Self::WIDTH;
        (row, Index::from_bit(Ordinal::<R>(ordinal as u8)))
    }
}

#[derive(Clone, Copy)]
struct Ordinal<const R: usize>(u8);

unsafe impl<const R: usize> array::raw::BitIndex<R> for Ordinal<R> {
    fn index(self) -> usize {
        usize::from(self.0)
    }

    fn from_index(slot: &array::Vacancy<R>) -> Self {
        const { assert!(R <= u8::MAX as usize) };
        Self(slot.index() as u8)
    }
}
