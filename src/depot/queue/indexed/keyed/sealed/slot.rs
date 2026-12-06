use std::marker;

use crate::depot::{
    self,
    index::Initialized,
    queue::{indexed::keyed, links},
};

/// One FIFO member retaining its exclusive slot owner.
#[repr(transparent)]
pub struct Slot<O: depot::raw::KeyOwner<P>, P = (), const LINKED: bool = true> {
    owner: O,
    plane: marker::PhantomData<fn(P) -> P>,
}

impl<O: depot::raw::KeyOwner<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>, P>
    Slot<O, P>
{
    pub fn try_new(owner: O) -> Result<Self, Slot<O, P, false>> {
        let (index, hook) = super::selected::<_, P>(&owner);
        if index.is_linked(&hook.raw) {
            Ok(Self::new(owner))
        } else {
            Err(Slot::new(owner))
        }
    }

    pub fn front<Q: depot::raw::KeyPlane<P, Slot = O>>(owner: Q) -> Option<Self> {
        Some(Self::new(Q::select(keyed::Fifo::first(owner)?)))
    }

    pub fn key(&self) -> O::Key {
        self.owner.parts().0
    }

    pub fn successor(&self) -> Option<depot::raw::Proof<(&O, links::Index), Initialized<P>>> {
        let index = self.owner.parts().1.raw.next_index()?;
        // SAFETY: membership retains this neighbor's initialization in the same owner and plane.
        Some(unsafe { depot::raw::Proof::new((&self.owner, index)) })
    }

    /// Transfers the original owner into its successor, retaining the tail otherwise.
    pub fn advance(self) -> Result<depot::raw::Proof<(O, links::Index), Initialized<P>>, Self> {
        let Some(index) = self.owner.parts().1.raw.next_index() else {
            return Err(self);
        };
        // SAFETY: the exclusive owner retains both linked slots in the same plane.
        Ok(unsafe { depot::raw::Proof::new((self.owner, index)) })
    }

    pub fn move_to_back(self) -> Self {
        let (index, hook) = super::selected::<_, P>(&self.owner);
        // SAFETY: the selected member and all its neighbors belong to this reciprocal FIFO.
        unsafe { self.owner.fifo().raw.rotate(&self, index, &hook.raw, false) };
        self
    }

    pub fn remove(self) -> Slot<O, P, false> {
        let (index, hook) = super::selected::<_, P>(&self.owner);
        // SAFETY: the retained slot owns this exact linked member and its neighbor mapping.
        let (vacant, _) = unsafe {
            self.owner
                .fifo()
                .raw
                .detach_hook::<false, 0, _>(&self, index, &hook.raw)
        };
        vacant.idle();
        Slot::new(self.owner)
    }
}

impl<O: depot::raw::KeyRoute<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>, P>
    Slot<O, P>
{
    pub fn transfer(self) -> Slot<O::Target, P> {
        self.remove().route().push::<false>()
    }
}

impl<
    O: depot::raw::KeyFinish<LINKED, P>
        + depot::raw::KeyOwner<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>,
    P,
    const LINKED: bool,
> Slot<O, P, LINKED>
{
    pub fn release(self) -> O::Output {
        // SAFETY: the original owner and its exact membership phase are consumed together.
        unsafe { self.owner.finish() }
    }
}

impl<O: depot::raw::KeyOwner<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>, P>
    Slot<O, P, false>
{
    pub fn try_vacant(owner: O) -> Result<Self, Slot<O, P>> {
        match Slot::<O, P>::try_new(owner) {
            Ok(linked) => Err(linked),
            Err(vacant) => Ok(vacant),
        }
    }

    pub fn push<const FRONT: bool>(self) -> Slot<O, P> {
        let (index, hook) = super::selected::<_, P>(&self.owner);
        let fifo = &self.owner.fifo().raw;
        let end = if FRONT { fifo.first() } else { fifo.last() };
        let adjacent = end.map(|index| {
            // SAFETY: the owner's FIFO retains this initialized endpoint.
            let link = O::link(unsafe { depot::raw::Proof::new((&self.owner, index)) });
            (index, depot::raw::EndpointHook::from(&link.raw))
        });
        // SAFETY: the retained owner supplies this exact plane and membership phase.
        unsafe {
            depot::raw::EndpointHook::from(&hook.raw).push::<FRONT, _>(
                fifo,
                index,
                links::Index::END,
                adjacent,
            )
        };
        Slot::new(self.owner)
    }
}

impl<O: depot::raw::KeyRoute<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>, P>
    Slot<O, P, false>
{
    pub fn route(self) -> Slot<O::Target, P, false> {
        // SAFETY: Route moves the same detached slot and root authority to its destination.
        Slot::new(unsafe { self.owner.route() })
    }
}

impl<O: depot::raw::KeyOwner<P>, P, const LINKED: bool> Slot<O, P, LINKED> {
    fn new(owner: O) -> Self {
        Self {
            owner,
            plane: marker::PhantomData,
        }
    }

    pub fn from_source(source: depot::raw::Proof<O, keyed::Membership<LINKED>>) -> Self {
        Self::new(source.into_inner())
    }
}

impl<O: depot::raw::KeyOwner<P>, P> Slot<O, P> {
    pub fn owner_mut(source: depot::raw::Proof<&mut Self, keyed::Exclusive>) -> &mut O {
        &mut source.into_inner().owner
    }
}

// SAFETY: a linked slot retains the owner's live, stable mapping of members in this plane.
unsafe impl<
    O: depot::raw::KeyOwner<P, Fifo = keyed::Fifo<<O as depot::raw::KeyOwner<P>>::Key, P>>,
    P,
> depot::raw::Hooks for Slot<O, P>
{
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        // SAFETY: this represented index names a live member of the retained owner and plane.
        &O::link(unsafe { depot::raw::Proof::new((&self.owner, index)) }).raw
    }
}
