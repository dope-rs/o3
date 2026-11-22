use cycle::Policy;

use crate::depot::arena::slab::{
    entries::{self, Installed},
    entry::Slot,
    external,
    key::{self, cycle},
};

impl<T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool, S>
    Slot<Installed<'_, T, MAX, M, N>, Tag, ROOT, S>
{
    pub fn publish(self) {
        drop(self.entry.into_parts().0);
    }
}

impl<T, Tag, const MAX: u32, M: entries::Mode, const N: usize, const ROOT: bool>
    Slot<Installed<'_, T, MAX, M, N>, Tag, ROOT>
{
    pub fn key(&self) -> key::Handle<Tag, MAX> {
        let entry = self.entry.sink();
        key::Handle::new(entry.index(), entry.generation())
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.entry.parts_mut().0.value_mut()
    }
}

impl<'a, T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, const ROOT: bool, S>
    Slot<Installed<'a, T, MAX, entries::Exclusive<RECYCLE>, N>, Tag, ROOT, S>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn commit(
        self,
    ) -> Slot<entries::Busy<'a, T, MAX, entries::Exclusive<RECYCLE>, N>, Tag, ROOT, S> {
        Slot::from_parts(self.entry.into_parts().0, self.state)
    }
}

impl<T, Tag, const MAX: u32, const RECYCLE: bool, const N: usize, const ROOT: bool>
    Slot<Installed<'_, T, MAX, entries::Exclusive<RECYCLE>, N>, Tag, ROOT>
where
    cycle::Mode<RECYCLE>: Policy,
{
    pub fn get(&self) -> &T {
        self.entry.sink().value()
    }

    pub fn reject(self) -> T {
        self.commit().remove()
    }
}

impl<'a, T, G: external::Generation, Tag, M: entries::Mode, const N: usize>
    external::Vacant<entries::Pending<'a, external::Stamped<T, G>, 1, M, N>, Tag, true, G>
{
    pub fn key(&self) -> external::Key<G, Tag> {
        external::Key::new(self.entry.index().raw(), self.state)
    }

    pub fn stage(
        self,
        value: T,
    ) -> external::Staged<Installed<'a, external::Stamped<T, G>, 1, M, N>, Tag> {
        let stamp = external::Stamped {
            generation: self.state,
            value,
        };
        Slot::from_parts(self.entry.stage(stamp), external::Logical)
    }
}

impl<T, G: external::Generation, Tag, M: entries::Mode, const N: usize>
    external::Staged<Installed<'_, external::Stamped<T, G>, 1, M, N>, Tag>
{
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.entry.parts_mut().0.value_mut().value
    }
}

impl<'a, T, G: external::Generation, Tag, const PARTITIONS: usize>
    external::StagedSlot<'a, T, G, Tag, PARTITIONS>
{
    pub fn get(&self) -> &T {
        &self.entry.sink().value().value
    }

    pub fn reject(self) -> T {
        self.commit().remove()
    }
}
