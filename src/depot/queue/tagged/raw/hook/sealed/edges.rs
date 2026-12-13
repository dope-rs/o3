use crate::depot::{
    self,
    queue::{At, links},
};

pub(super) unsafe fn head<S: depot::raw::TagStore>(store: &S, lane: links::Index) -> &S::Head {
    links::Index::resolve(unsafe { At::new(store.heads().as_ref(), lane) })
}

unsafe fn node<S: depot::raw::TagStore>(store: &S, word: u32) -> links::Neighbor<'_, S::Head> {
    let index = unsafe { links::Index::new_raw(word) };
    links::Neighbor::Node(index, unsafe { &store.hook(index).0 })
}

/// # Safety
/// The word belongs to this root's unchanged initialized reciprocal topology.
pub(super) unsafe fn resolve<S: depot::raw::TagStore>(
    word: u32,
    store: &S,
) -> links::Neighbor<'_, S::Head> {
    if store.is_node(word) {
        unsafe { node(store, word) }
    } else {
        let lane = unsafe { links::Index::new_raw(!word) };
        links::Neighbor::Head(word, unsafe { head(store, lane) })
    }
}

pub(super) unsafe fn detach<'a, S: depot::raw::TagStore>(
    store: &'a S,
    previous: links::Neighbor<'a, S::Head>,
    next: u32,
) {
    let next = match previous {
        links::Neighbor::Head(endpoint, head) if next == endpoint => {
            links::Neighbor::Head(endpoint, head)
        }
        links::Neighbor::Head(..) => unsafe { node(store, next) },
        links::Neighbor::Node(..) => unsafe { resolve(next, store) },
    };
    unsafe { links::Hook::detach(previous, next) };
}
