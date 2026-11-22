use tagged::entry;

use crate::depot::{
    array::Index,
    queue::{links, tagged},
};

/// Exclusive detached membership. An unwritten slot can only be filled or abandoned.
pub struct Vacant<E: crate::depot::raw::TagEntry, const INITIALIZED: bool = true>(E);

impl<E: crate::depot::raw::TagEntry, const INITIALIZED: bool> Vacant<E, INITIALIZED> {
    /// # Safety
    /// The entry owns this detached slot. Its payload is initialized exactly when INITIALIZED.
    pub(in crate::depot) unsafe fn new(entry: E) -> Self {
        Self(entry)
    }
}

impl<E: crate::depot::raw::TagEntry> Vacant<E, false> {
    /// # Safety
    /// A detached hook in this exclusive entry denotes an unwritten payload.
    pub(in crate::depot) unsafe fn try_new<C>(entry: E) -> Result<Self, entry::Error<C>> {
        use tagged::hook::Link;

        let index = entry.index();
        let hook = entry.hook();
        let previous = hook.previous.get();
        if previous != Link::node(index) {
            let cause = entry::Error::Linked {
                index,
                previous: crate::depot::raw::EndpointWord::raw(previous),
                next: crate::depot::raw::EndpointWord::raw(hook.next.get()),
            };
            return Err(cause);
        }
        Ok(Self(entry))
    }
}

impl<E: crate::depot::raw::TagEntry> Vacant<E> {
    pub fn entry(&self) -> &E {
        &self.0
    }

    pub fn into_inner(self) -> E {
        self.0
    }

    pub fn push_at<const FRONT: bool, const N: usize>(self, lane: Index<N>) -> tagged::Linked<E>
    where
        E::Store: crate::depot::raw::TagStore<Heads = [links::Chain; N]>,
    {
        self.push_with::<FRONT>(|entry| tagged::Endpoint::indexed(entry.store(), lane))
    }

    pub fn detach(entry: E) -> Self {
        use tagged::hook::Link;

        if entry.hook().previous.get() == Link::node(entry.index()) {
            return Self(entry);
        }
        // SAFETY: private Hook transitions admit exactly detached or reciprocal linked membership.
        unsafe { tagged::Linked::new(entry) }.unlink()
    }
    fn push_with<const FRONT: bool>(
        self,
        destination: impl FnOnce(&E) -> tagged::Endpoint<&E::Store>,
    ) -> tagged::Linked<E> {
        const { assert!(E::INITIALIZED) };
        use tagged::hook::Link;

        let lane = destination(&self.0);
        let index = self.0.index();
        let hook = self.0.hook();
        let endpoint = Link::endpoint(lane.endpoint());
        let head = lane.head();
        let adjacent = tagged::raw::Head::adjacent::<FRONT>(head).map(|index| {
            // SAFETY: the retained lane owns this initialized endpoint.
            (
                index,
                unsafe { crate::depot::raw::TagStore::hook(lane.as_ref(), index) }.parts(),
            )
        });
        // SAFETY: vacancy and its selected endpoint retain this exact reciprocal lane.
        unsafe {
            hook.parts()
                .push::<FRONT, _>(head, index, endpoint, adjacent)
        };
        // SAFETY: the detached entry was inserted exactly once into its own lane.
        unsafe { tagged::Linked::new(self.0) }
    }
}

impl<E: crate::depot::raw::TagTarget> Vacant<E> {
    pub fn push<const FRONT: bool>(self) -> tagged::Linked<E> {
        self.push_with::<FRONT>(E::lane)
    }
}

impl<E: crate::depot::raw::TagEntry> tagged::Vacant<E>
where
    E::Store: crate::depot::raw::LaneStore,
{
    /// # Safety
    /// This vacancy owns the initialized payload just detached from its lane.
    pub(in crate::depot) unsafe fn take(self) -> <E::Store as crate::depot::raw::LaneStore>::Item {
        unsafe {
            (*<E::Store as crate::depot::raw::LaneStore>::node(self.entry())
                .value
                .get())
            .assume_init_read()
        }
    }

    /// # Safety
    /// This vacancy was obtained by detaching an initialized resident.
    pub(in crate::depot) unsafe fn retire(self) {
        unsafe {
            (*<E::Store as crate::depot::raw::LaneStore>::node(self.entry())
                .value
                .get())
            .assume_init_drop()
        };
    }
}

impl<E: crate::depot::raw::TagTarget> tagged::Vacant<E, false>
where
    E::Store: crate::depot::raw::LaneStore,
{
    pub(in crate::depot) fn insert_linked<const FRONT: bool>(
        self,
        value: <E::Store as crate::depot::raw::LaneStore>::Item,
    ) -> tagged::Linked<E> {
        // SAFETY: vacancy retains the exact exclusive payload and protects its hook.
        unsafe {
            (*<E::Store as crate::depot::raw::LaneStore>::node(&self.0)
                .value
                .get())
            .write(value)
        };
        // SAFETY: the write initialized this exact payload while its hook stayed detached.
        unsafe { Vacant::new(self.0) }.push::<FRONT>()
    }
}
