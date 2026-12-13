use crate::{
    base::cell::region,
    depot::{arena::linked, capacity},
    mem::slot,
};
use std::mem;

#[must_use]
#[repr(transparent)]
pub struct Vacant<T, H: linked::Source<T>, Tag = ()>(
    pub(super) linked::raw::Slot<T, H, Tag, false>,
);

impl<T, H: linked::Source<T>, Tag> Vacant<T, H, Tag> {
    /// # Safety
    /// The owner retains this detached uninitialized node and its sole return entitlement.
    pub(crate) unsafe fn detached(owner: H, index: linked::raw::Index<Tag>) -> Self {
        Self(unsafe { linked::raw::Slot::new(owner, index) })
    }

    pub(crate) fn try_new(owner: H) -> Option<Self> {
        const { assert!(H::TRACK) };
        if owner.store().available() == 0 {
            return None;
        }
        Some(Self::claim(Self::debit(owner)))
    }

    pub(super) fn debit(owner: H) -> linked::raw::Debit<H> {
        if H::TRACK {
            owner.store().debit(capacity::Count::new(1));
        }
        linked::raw::Debit(owner)
    }

    /// # Safety
    /// This exact owner has one available slot.
    pub unsafe fn reserve(owner: H) -> Self {
        Self::claim(Self::debit(owner))
    }

    pub(super) fn claim(linked::raw::Debit(owner): linked::raw::Debit<H>) -> Self {
        let (index, _) = unsafe { owner.store().claim(None) };
        unsafe { Self::detached(owner, index) }
    }

    /// # Safety
    /// This exact owner has one available slot.
    pub(crate) unsafe fn insert_one<const BRANCH: u8>(
        owner: H,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) -> linked::raw::Live<T, H, Tag> {
        linked::raw::Live::claim::<BRANCH>(Self::debit(owner), value)
    }

    pub fn get_mut(&mut self) -> &mut mem::MaybeUninit<T> {
        let node = self.0.node();
        // SAFETY: this vacancy solely owns the exact uninitialized field.
        unsafe { &mut *node.value.get() }
    }

    /// # Safety
    /// This exact field contains an initialized T and retains no value loans.
    pub unsafe fn assume_init(self) -> linked::raw::Live<T, H, Tag> {
        self.0.node().next.set(linked::raw::Store::<T>::END);
        unsafe { self.initialized() }
    }

    pub fn insert(self, value: T) -> linked::raw::Live<T, H, Tag> {
        let node = self.0.node();
        unsafe { node.value_ptr().write(value) };
        node.next.set(linked::raw::Store::<T>::END);
        unsafe { self.initialized() }
    }

    unsafe fn initialized(self) -> linked::raw::Live<T, H, Tag> {
        let (owner, index) = unsafe { self.0.into_parts() };
        unsafe { linked::raw::Live::detached(owner, index) }
    }
}

type Placed<'p, T> =
    slot::Occupied<'p, T, region::Identity<'p>, slot::Bare, slot::raw::Guard<'p, T>>;

impl<T, M, H: linked::Source<(T, M)>, Tag> Vacant<(T, M), H, Tag> {
    pub fn try_insert<E>(
        mut self,
        metadata: M,
        write: impl for<'p> FnOnce(
            slot::Vacant<'p, T, region::Identity<'p>>,
        ) -> Result<Placed<'p, T>, E>,
    ) -> Result<linked::raw::Live<(T, M), H, Tag>, E> {
        region::Seed::scope(self.get_mut(), |seed, place| {
            let (field, tail, join) = slot::Vacant::new(place).split(seed);
            let value = write(field)?;
            join.insert(value, tail.insert(metadata)).detach();
            Ok(())
        })?;
        Ok(unsafe { self.assume_init() })
    }
}

impl<T, Tag, const TRACK: bool> crate::mem::Return
    for Vacant<T, linked::raw::Bound<'_, T, Tag, TRACK>, Tag>
{
    type Item = T;

    fn return_item(self, item: T) {
        self.insert(item).publish::<true>();
    }
}

impl<T, Tag, const TRACK: bool> Vacant<T, linked::raw::Bound<'_, T, Tag, TRACK>, Tag> {
    pub fn append(self, value: T) {
        self.insert(value).publish::<false>();
    }
}
