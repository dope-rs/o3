use crate::buffer::storage::NonEmpty;
use crate::{
    buffer,
    buffer::segments::{
        Chain, Handle, Header, Pool,
        chain::{edit, view},
        handles,
    },
};

/// An exclusive, nonempty front whose owner can be inspected or taken.
pub struct Front<'a, T, H: Handle<T> = Pool<T>> {
    pub(in crate::buffer::segments::chain) sequence: &'a mut Chain<T, H>,
}

impl<'a, T: buffer::raw::Segment, H: Handle<T>> Front<'a, T, H> {
    pub fn get(&self) -> &T {
        // SAFETY: Front retains the original exclusive nonempty sequence loan.
        match unsafe { self.sequence.occupied() } {
            view::Occupied::Single(_, item) => item,
            view::Occupied::Multi(desc) => {
                // SAFETY: this retained descriptor owns its initialized front in this exact store.
                unsafe { handles::nodes(&self.sequence.handle).value(desc.links.head_raw()) }
            }
        }
        .get_ref()
    }

    pub(in crate::buffer::segments::chain) fn position(&self) -> handles::Occupied {
        // SAFETY: every Front constructor retains exclusive ownership of a nonempty sequence.
        unsafe { self.sequence.key.occupied() }
    }

    pub fn pop(self) -> T {
        self.take().into_storage()
    }

    /// Removes and returns the admitted nonempty front owner.
    #[inline(always)]
    pub fn take(self) -> NonEmpty<T> {
        let owner = match self.position() {
            // SAFETY: the exclusive front retains the single key just decoded.
            handles::Occupied::Single(index) => unsafe { self.sequence.unlink_one(index) },
            handles::Occupied::Multi(index) => {
                edit::Multi {
                    sequence: self.sequence,
                    index,
                }
                .unlink::<false>()
                .0
            }
        };
        owner.take().0
    }
}

const _: () = {
    assert!(size_of::<Front<'static, (), Pool<()>>>() == size_of::<usize>());
    assert!(size_of::<Option<Front<'static, (), Pool<()>>>>() == size_of::<usize>());
    assert!(size_of::<Front<'static, (), &Header<()>>>() == size_of::<usize>());
    assert!(size_of::<Option<Front<'static, (), &Header<()>>>>() == size_of::<usize>());
};
