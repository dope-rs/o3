use o3::{
    base::num::bounded,
    depot::{
        self,
        queue::{links, round::values},
    },
};

pub mod indexed;
pub mod keyed;

#[derive(Clone, Copy)]
pub struct Reentry(pub *const values::Values<Self, 1, 1>);

impl PartialEq for Reentry {
    fn eq(&self, _: &Self) -> bool {
        // SAFETY: the test keeps this owner alive and unmoved through every comparison.
        let owner = unsafe { &*self.0 };
        owner.try_slot(0).is_ok_and(|slot| slot.take().is_some())
    }
}

pub fn try_sequence(factor: usize) -> Result<impl Fn(links::Index) -> usize, bounded::Error> {
    let factor =
        bounded::Usize::<{ usize::MAX / <links::Index as depot::raw::Word>::MAX.get() }>::ZERO
            .try_add(factor)?;
    Ok(move |index: links::Index| index.get() * factor.get())
}
