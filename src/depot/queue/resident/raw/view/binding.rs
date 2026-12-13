use std::{cell, marker::PhantomData, ptr};

use crate::depot::queue::{
    At, Attach, Linked, links,
    resident::{self, Grant, Lanes, Reject, handoff},
};

pub(in crate::depot::queue::resident) struct Binding<'a, T> {
    owner: &'a T,
    index: links::Index,
    lane: links::Index,
    target: PhantomData<cell::Cell<&'a T>>,
}

impl<'a, W, L, G, P: Grant> Binding<'a, Lanes<W, L, G, P>> {
    pub(in crate::depot::queue::resident) fn lane(
        &self,
    ) -> resident::raw::Selected<'a, W, L, G, P> {
        unsafe { At::new(self.owner, self.lane) }
    }

    fn view(&self) -> resident::raw::View<'a, resident::raw::Entry<W, G>> {
        resident::raw::View::at(unsafe { At::new(self.owner.storage.as_ref(), self.index) })
    }

    /// # Safety
    /// The selected hook belongs to the binding and is linked in this lane.
    unsafe fn unlink(
        lane: resident::raw::Selected<'a, W, L, G, P>,
        view: &resident::raw::View<'a, resident::raw::Entry<W, G>>,
    ) -> links::raw::Detached<'a> {
        Linked::<_, false, false>(resident::raw::View::join(lane), view.key, view.item.hook())
            .detach::<false>()
    }

    pub(in crate::depot::queue::resident) fn keep(
        active: &mut Option<Self>,
        lane: resident::raw::Selected<'a, W, L, G, P>,
        value: W,
    ) -> Result<(), Reject<P>>
    where
        W: Copy,
    {
        let (owner, key) = lane.parts();
        let index = key.get();
        let view = match active {
            Some(binding) => {
                let view = binding.view();
                let same = ptr::eq(binding.owner, owner);
                let linked = same && binding.index.is_linked(view.hook());
                if !linked
                    && let Some(index) = P::from_lane(index)
                    && view.is_parked()
                {
                    return Err(Reject::GrantPending { index });
                }
                if !same {
                    return Err(Reject::Active { index });
                }
                if !linked || binding.lane != key {
                    let source = binding.lane();
                    binding.lane = key;
                    let target = resident::raw::View::join(binding.lane());
                    // SAFETY: this lease owns the selected node in either its linked or idle state.
                    let vacant = if linked {
                        unsafe { Self::unlink(source, &view) }
                    } else {
                        unsafe { view.detached() }
                    };
                    Attach(target, vacant).push();
                }
                view
            }
            None => {
                // SAFETY: the free list and destination lane belong to this resident store.
                let view = unsafe {
                    resident::raw::View::reserve_back(&owner.free, owner.storage.as_ref())
                }
                .ok_or(Reject::Full { index })?;
                Attach(resident::raw::View::join(lane), unsafe { view.detached() }).push();
                *active = Some(Self {
                    owner,
                    index: view.key,
                    lane: key,
                    target: PhantomData,
                });
                view
            }
        };
        view.initialize(value);
        Ok(())
    }

    pub(in crate::depot::queue::resident) fn remove(&self) -> handoff::Cancel<G> {
        let view = self.view();
        let (vacant, result) = if self.index.is_linked(view.hook()) {
            // SAFETY: this lease owns the selected node in its current lane.
            let vacant = unsafe { Self::unlink(self.lane(), &view) };
            (vacant, handoff::Cancel::Wake)
        } else {
            let result = if P::from_lane(self.lane.get()).is_some() && view.is_parked() {
                // SAFETY: the parked slot exclusively holds a grant until recycling.
                handoff::Cancel::Grant(unsafe { view.take_grant() })
            } else {
                handoff::Cancel::Empty
            };
            (unsafe { view.detached() }, result)
        };
        self.owner.free.recycle(vacant);
        result
    }
}

impl<W, L, G> Binding<'_, Lanes<W, L, G, usize>> {
    pub(in crate::depot::queue::resident) fn take_grant(
        active: &mut Option<Self>,
    ) -> handoff::Grant<G> {
        let Some(binding) = active else {
            return handoff::Grant::Empty;
        };
        let view = binding.view();
        if !view.is_parked() {
            return handoff::Grant::Pending;
        }
        // SAFETY: the parked marker proves this lease owns an initialized, unlinked grant.
        let grant = unsafe { view.take_grant() };
        binding.owner.free.recycle(unsafe { view.detached() });
        *active = None;
        handoff::Grant::Ready(grant)
    }
}
