use crate::depot::{
    self,
    arena::slab::key,
    queue::{
        indexed::slab::{self, Slab, Slot},
        links,
    },
};

pub(super) mod drain;
pub(super) mod paired;
mod project;
pub(super) mod slot;
pub(super) mod vacant;

pub(super) fn live<
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
>(
    block: &depot::raw::IndexedBlock<T, Tag, MAX, H, N, C>,
    key: key::Handle<Tag, MAX, links::Index>,
) -> Result<links::Index, slab::Error<Tag, MAX, C>> {
    let index = key.index();
    let ready = block.state().initialized;
    if index.raw() >= ready {
        let capacity = block.shape.capacity();
        return Err(if index.get() >= capacity.count().get() {
            slab::Error::Index { key, capacity }
        } else {
            slab::Error::Uninit {
                key,
                initialized: ready,
            }
        });
    }
    // SAFETY: index lies in this retained block's initialized metadata prefix.
    let meta = unsafe { block.metadata.add(index.get()).as_ref() };
    let actual = meta.generation;
    if !H::is_linked(&meta.hook, index) {
        return Err(if meta.hook.next() == index.raw() {
            slab::Error::Retired { key, actual }
        } else {
            slab::Error::Free { key, actual }
        });
    }
    if actual != key.generation() {
        return Err(slab::Error::Generation { key, actual });
    }
    Ok(index)
}

pub(super) fn pop<T, Tag, const MAX: u32, C: depot::raw::Count>(
    core: &mut Slab<T, Tag, MAX, links::Hook, 0, C>,
) -> Option<Slot<'_, T, Tag, MAX, links::Hook, 0, C, false>> {
    let index = core.chain.first()?;
    // SAFETY: this exclusive chain retains its front until immediate retirement.
    unsafe { depot::raw::Hooks::detach::<true>(&core.block, &core.chain, index) };
    Some(Slot { core, index })
}

pub(super) fn front<
    'a,
    T,
    Tag,
    const MAX: u32,
    H: depot::raw::IndexedHook,
    const N: usize,
    C: depot::raw::Count,
>(
    block: &'a depot::raw::IndexedBlock<T, Tag, MAX, H, N, C>,
    chain: &links::raw::Chain,
) -> Option<(key::Handle<Tag, MAX, links::Index>, &'a T)> {
    let index = chain.first()?;
    // SAFETY: the slab's original chain retains this live generation and payload.
    Some(unsafe { block.pair(index) })
}
