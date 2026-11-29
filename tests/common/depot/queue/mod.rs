use o3::depot::queue::round::values;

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
