use std::marker;

use crate::{
    base::cell::region,
    buffer,
    buffer::{bytes::scope, pool, pool::owners, resident, storage},
    mem::rc,
};

/// Immutable storage whose selections retain this exact owner's identity.
///
/// Selections cannot escape their owner scope.
/// Source views remain on the owner's thread.
#[repr(transparent)]
pub struct Owner<'id, S> {
    storage: S,
    brand: marker::PhantomData<*mut &'id ()>,
}

impl<'id, S: buffer::raw::Source> Owner<'id, S> {
    pub fn view(&self) -> scope::View<'_, 'id> {
        scope::View {
            bytes: self.storage.as_ref(),
            brand: self.brand,
        }
    }
}

impl<'id, S: buffer::raw::Store> Owner<'id, S> {
    pub fn project(mut self, range: scope::Range<'id>) -> S {
        S::project(unsafe { buffer::raw::Input::from_parts(&mut self.storage, range.bounds) });
        self.storage
    }
}

impl<'a, 'id, S: buffer::raw::Source + ?Sized> Owner<'id, &'a S> {
    /// Preserves the original shared borrow beyond this temporary scope owner.
    pub fn borrow(&self) -> scope::View<'a, 'id> {
        scope::View {
            bytes: self.storage.as_ref(),
            brand: self.brand,
        }
    }
}

impl Owner<'_, storage::Shared<resident::State<'_>>> {
    /// Retains this same immutable extent and identity through the exact clone.
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            storage: self.storage.try_clone()?,
            brand: self.brand,
        })
    }
}

impl<'id, S> Owner<'id, S> {
    pub fn new(storage: S, _: region::Seed<'id>) -> Self {
        Self {
            storage,
            brand: marker::PhantomData,
        }
    }

    pub fn into_inner(self) -> S {
        self.storage
    }
}

impl<S: AsRef<[u8]>> AsRef<[u8]> for Owner<'_, S> {
    fn as_ref(&self) -> &[u8] {
        self.storage.as_ref()
    }
}

const _: () = {
    assert!(
        size_of::<Owner<'static, pool::Span<owners::Plain<pool::Layout>, pool::Owned, pool::Frozen>>>(
        ) == size_of::<pool::Span<owners::Plain<pool::Layout>, pool::Owned, pool::Frozen>>()
    );
    assert!(
        size_of::<
            Option<
                Owner<'static, pool::Span<owners::Plain<pool::Layout>, pool::Owned, pool::Frozen>>,
            >,
        >() == size_of::<Option<pool::Span<owners::Plain<pool::Layout>, pool::Owned, pool::Frozen>>>(
        )
    );
    assert!(size_of::<Owner<'static, storage::Shared>>() == size_of::<storage::Shared>());
};
