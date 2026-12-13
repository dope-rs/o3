use crate::depot::{
    self,
    queue::{At, links},
};

pub(in crate::depot::queue) enum Vacant {}

impl<'a> At<'a, links::Hook, Vacant> {
    pub(in crate::depot::queue) fn claim_hook(self) -> links::raw::Detached<'a> {
        unsafe { links::raw::Detached::new(self.owner, self.index) }
    }
}

impl<'a, H: depot::raw::Hooks + ?Sized> At<'a, H, Vacant> {
    pub(in crate::depot::queue) fn claim(self) -> links::raw::Detached<'a> {
        unsafe { At::new(self.owner.hook_raw(self.index), self.index) }.claim_hook()
    }
}
