use std::marker;

use crate::depot::{
    self,
    index::Initialized,
    queue::{indexed::keyed, links, tagged},
};

/// One FIFO member retaining its exclusive slot owner.
#[repr(transparent)]
pub struct Slot<O: depot::raw::KeyOwner<P>, P = (), const LINKED: bool = true> {
    pub(super) owner: O,
    plane: marker::PhantomData<fn(P) -> P>,
}

impl<O: depot::raw::KeyOwner<P>, P> Slot<O, P> {
    pub fn try_new(owner: O) -> Result<Self, Slot<O, P, false>> {
        let (index, hook) = owner.parts();
        if index.is_linked(&hook.raw) {
            Ok(Self::new(owner))
        } else {
            Err(Slot::new(owner))
        }
    }

    pub fn key(&self) -> O::Key {
        self.owner.key()
    }

    pub fn successor(&self) -> Option<depot::raw::Proof<(&O, links::Index), Initialized<P>>> {
        let index = self.parts().1.next_index()?;
        // SAFETY: membership retains this neighbor's initialization in the same owner and plane.
        Some(unsafe { depot::raw::Proof::initialized((&self.owner, index)) })
    }

    /// Transfers the original owner into its successor, retaining the tail otherwise.
    pub fn advance(self) -> Result<depot::raw::Proof<(O, links::Index), Initialized<P>>, Self> {
        let Some(index) = self.parts().1.next_index() else {
            return Err(self);
        };
        // SAFETY: the exclusive owner retains both linked slots in the same plane.
        Ok(unsafe { depot::raw::Proof::initialized((self.owner, index)) })
    }

    pub fn move_to_back(self) -> Self {
        let (index, hook) = self.parts();
        // SAFETY: the selected member and all its neighbors belong to this reciprocal FIFO.
        unsafe { self.owner.fifo().raw.rotate(&self, index, hook, false) };
        self
    }

    pub fn remove(self) -> Slot<O, P, false> {
        let (index, hook) = self.parts();
        // SAFETY: the retained slot owns this exact linked member and its neighbor mapping.
        unsafe { self.owner.fifo().raw.unlink::<false>(&self, index, hook) };
        Slot::new(self.owner)
    }
}

impl<O: depot::raw::KeyOwner<P>, P> Slot<O, P, false> {
    pub fn try_vacant(owner: O) -> Result<Self, Slot<O, P>> {
        match Slot::<O, P>::try_new(owner) {
            Ok(linked) => Err(linked),
            Err(vacant) => Ok(vacant),
        }
    }

    pub fn push<const FRONT: bool>(self) -> Slot<O, P> {
        let (index, hook) = self.parts();
        let fifo = &self.owner.fifo().raw;
        let end = tagged::raw::Head::adjacent::<FRONT>(fifo);
        let adjacent = end.map(|index| {
            // SAFETY: the owner's FIFO retains this initialized endpoint.
            let link = O::link(unsafe { depot::raw::Proof::initialized((&self.owner, index)) });
            (index, &link.raw)
        });
        // SAFETY: the retained owner supplies this exact plane and membership phase.
        unsafe { hook.push::<FRONT, _>(fifo, index, links::Index::END, adjacent) };
        Slot::new(self.owner)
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

    pub(super) fn parts(&self) -> (links::Index, &links::Hook) {
        let (index, link) = self.owner.parts();
        (index, &link.raw)
    }

    pub fn release(self) -> O
    where
        O: depot::raw::KeyFinish<LINKED, P>,
    {
        self.owner
    }
}

// SAFETY: a linked slot retains the owner's live, stable mapping of members in this plane.
unsafe impl<O: depot::raw::KeyOwner<P>, P> depot::raw::Hooks for Slot<O, P> {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        // SAFETY: this represented index names a live member of the retained owner and plane.
        &O::link(unsafe { depot::raw::Proof::initialized((&self.owner, index)) }).raw
    }
}
