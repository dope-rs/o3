use crate::depot::{
    self,
    queue::{indexed::keyed, links},
};

pub(super) mod fifo;
pub(super) mod slot;

fn selected<O: depot::raw::KeyOwner<P>, P>(owner: &O) -> (links::Index, &keyed::Link<O::Key, P>) {
    let (key, link) = owner.parts();
    // SAFETY: the selected key and link are paired, and the key excludes the end sentinel.
    (
        unsafe { links::Index::new_usize(depot::raw::Address::index(key)) },
        link,
    )
}
