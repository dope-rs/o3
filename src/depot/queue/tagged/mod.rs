//! Compact endpoint-tagged membership.

pub mod entry;
mod error;
pub mod raw;
pub mod shape;
pub use error::Error;
pub use shape::Domain;

use std::num::NonZero;

pub(in crate::depot) fn clear<S: crate::depot::raw::LaneStore>(store: &mut S) {
    for lane in 0..store.heads().as_ref().len() {
        // SAFETY: this immutable domain represents every head below the sentinel.
        let endpoint = unsafe { NonZero::new_unchecked(u32::MAX - lane as u32) };
        while let Some(index) =
            raw::Head::first(unsafe { store.heads().as_ref().get_unchecked(lane) })
        {
            // SAFETY: this original head retains the initialized payload until its unlink.
            let node = unsafe { store.nodes().get_unchecked(index.get()) };
            unsafe {
                node.hook.unlink_front(store, endpoint, index);
                (*node.value.get()).assume_init_drop();
            }
        }
    }
}
