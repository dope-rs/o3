use std::{mem, num::NonZero, ops};

use crate::{
    alloc,
    base::Zero,
    buffer::{
        self,
        bytes::bounded::Value,
        hold, pool, resident,
        segments::ranges,
        storage,
        write::{self, Sink as _, consume},
    },
    mem::{Rejected, rc, slot},
};

mod line;
mod rewrite;
mod str;
mod tagged;

pub use line::{Columns, Line};
pub use rewrite::{Padded, Rewrite, Suffix};
pub use str::Str;
pub use tagged::Tagged;

/// One byte owner whose exposed mutations preserve a nonempty initialized extent.
#[derive(Debug)]
#[repr(transparent)]
pub struct NonEmpty<T>(pub(in crate::buffer::storage) T);

impl<T: buffer::raw::Source> NonEmpty<T> {
    pub fn try_new(value: T) -> Result<Self, Rejected<T, Zero>> {
        if value.as_ref().is_empty() {
            return Err(Rejected::new(value, Zero));
        }
        Ok(Self(value))
    }
}

impl<T> NonEmpty<T> {
    pub const fn as_inner(&self) -> &T {
        &self.0
    }

    pub fn into_storage(self) -> T {
        self.0
    }
}

impl<T, const N: usize> TryFrom<(T, &[u8; N])> for NonEmpty<T>
where
    T: buffer::raw::Source + write::raw::Writer<Len = u32>,
{
    type Error = consume::Error;

    fn try_from((mut value, source): (T, &[u8; N])) -> Result<Self, Self::Error> {
        const { assert!(N != 0) };
        value.write_slice(source)?;
        Ok(Self(value))
    }
}

impl<'a, T: buffer::raw::Source + buffer::raw::Exclusive> From<&'a mut NonEmpty<T>>
    for write::raw::Spare<'a>
{
    fn from(value: &'a mut NonEmpty<T>) -> Self {
        write::SpareExt::spare(&mut value.0)
    }
}

impl ops::DerefMut for NonEmpty<pool::Span> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut_slice()
    }
}

impl<const N: usize> TryFrom<(write::raw::Grant, &[u8; N])> for Value<NonEmpty<Vec<u8>>> {
    type Error = (write::raw::Grant, consume::Error);

    fn try_from((mut grant, tail): (write::raw::Grant, &[u8; N])) -> Result<Self, Self::Error> {
        const { assert!(N != 0) };
        let mut out = grant.spare();
        if let Err(error) = out.write_slice(tail) {
            return Err((grant, error));
        }
        write::Commit::commit(out);
        Ok(Value(NonEmpty(grant.into_inner().into_inner())))
    }
}

impl<T: AsRef<[u8]>> AsRef<[u8]> for NonEmpty<T> {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl<T: buffer::Residency> buffer::Residency for NonEmpty<T> {
    fn resident(&self) -> usize {
        self.0.resident()
    }
}

impl<T: AsRef<[u8]>> ops::Deref for NonEmpty<T> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl ops::DerefMut for NonEmpty<Vec<u8>> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut_slice()
    }
}

impl<T: AsRef<[u8]>> NonEmpty<T> {
    pub fn len(&self) -> NonZero<usize> {
        // SAFETY: only stable, nonempty sources can be admitted, and all exposed mutations preserve one byte.
        unsafe { NonZero::new_unchecked(self.as_ref().len()) }
    }
}

impl<'d> From<NonEmpty<&'d [u8]>> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(source: NonEmpty<&'d [u8]>) -> Self {
        Self(source.0.into())
    }
}

impl From<storage::raw::Init> for NonEmpty<storage::Shared> {
    fn from(init: storage::raw::Init) -> Self {
        Self(init.into_buf().into())
    }
}

impl TryFrom<NonEmpty<&[u8]>> for NonEmpty<storage::Shared> {
    type Error = storage::AllocError;

    fn try_from(source: NonEmpty<&[u8]>) -> Result<Self, Self::Error> {
        storage::raw::Init::try_from(source).map(Self::from)
    }
}

impl TryFrom<NonEmpty<Vec<u8>>> for NonEmpty<storage::Shared> {
    type Error = alloc::Exhausted;

    fn try_from(mut source: NonEmpty<Vec<u8>>) -> Result<Self, Self::Error> {
        storage::raw::Tag::try_vec(&mut source.0).map(Self)
    }
}

impl<'d, const N: usize> From<&'d [u8; N]> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(bytes: &'d [u8; N]) -> Self {
        const { assert!(N != 0) };
        Self::from(NonEmpty(bytes.as_slice()))
    }
}

impl<T: buffer::raw::Retained> NonEmpty<T> {
    pub(in crate::buffer) fn into_run<'d>(self) -> NonEmpty<storage::Shared<resident::State<'d>>>
    where
        T: Into<storage::Shared<resident::State<'d>>>,
    {
        NonEmpty(self.0.into())
    }

    pub(in crate::buffer) fn tail(&mut self, amount: usize) -> Option<usize> {
        buffer::raw::strict_prefix(&mut self.0, amount)
    }

    pub fn try_split(&mut self, limit: NonZero<usize>) -> Result<Option<Self>, rc::Error> {
        T::try_split(&mut self.0, limit.get())
    }
}

impl From<NonEmpty<storage::Shared>> for NonEmpty<storage::Shared<resident::State<'_>>> {
    fn from(owner: NonEmpty<storage::Shared>) -> Self {
        Self(owner.0.into())
    }
}

impl<'d> From<NonEmpty<&mut storage::Shared<resident::State<'d>>>>
    for NonEmpty<storage::Shared<resident::State<'d>>>
{
    fn from(source: NonEmpty<&mut storage::Shared<resident::State<'d>>>) -> Self {
        Self(mem::take(source.0))
    }
}

impl<S: ?Sized> NonEmpty<buffer::View<'_, S>> {
    pub(in crate::buffer) fn try_hold<'d>(
        self,
        budget: resident::Budget<'d, S::Payer>,
        choice: bool,
    ) -> Result<NonEmpty<storage::Shared<resident::State<'d>>>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        let mut owner = mem::MaybeUninit::<storage::Shared<resident::State<'d>>>::uninit();
        let out = slot::Vacant::new(&mut owner);
        let owner = if choice {
            S::try_retain(self.0, budget, out)?
        } else {
            S::try_copy(self.0, budget, out)?
        };
        Ok(NonEmpty(owner.into_inner()))
    }
}

impl<T: buffer::raw::Retained> NonEmpty<buffer::View<'_, T>> {
    pub fn try_retain(&self) -> Result<NonEmpty<T>, rc::Error> {
        let view = buffer::View::<storage::Shared<T::Backing>> {
            source: self.0.source.borrow(),
            proof: self.0.proof,
        };
        Ok(NonEmpty(view.try_clone()?.into()))
    }
}

impl<K: buffer::raw::Backing, M, S> NonEmpty<pool::Span<K, M, S>> {
    pub(in crate::buffer) fn span(span: pool::Span<K, M, S>) -> Option<Self> {
        (!span.is_empty()).then_some(Self(span))
    }
}

impl NonEmpty<storage::Shared> {
    pub(in crate::buffer) fn projected(
        input: buffer::raw::Input<storage::Shared, NonZero<usize>>,
    ) -> Self {
        Self(input.into_parts().0)
    }
}

impl<'d> From<hold::raw::Only<'d>> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(selected: hold::raw::Only<'d>) -> Self {
        Self(selected.into_inner())
    }
}

impl<'a> NonEmpty<&'a [u8]> {
    pub(in crate::buffer) fn from_run(
        owner: &'a NonEmpty<storage::Shared<resident::State<'_>>>,
    ) -> Self {
        Self(owner.as_ref())
    }

    pub(in crate::buffer) fn from_range(owner: &'a ranges::Owned<'_>) -> Self {
        Self(owner.first())
    }
}

const _: () = {
    assert!(size_of::<NonEmpty<Vec<u8>>>() == size_of::<Vec<u8>>());
    assert!(size_of::<Option<NonEmpty<Vec<u8>>>>() == size_of::<Option<Vec<u8>>>());
    assert!(
        size_of::<NonEmpty<storage::Shared<resident::State<'static>>>>()
            == size_of::<storage::Shared<resident::State<'static>>>()
    );
    assert!(
        align_of::<NonEmpty<storage::Shared<resident::State<'static>>>>()
            == align_of::<storage::Shared<resident::State<'static>>>()
    );
    assert!(
        size_of::<Option<NonEmpty<storage::Shared<resident::State<'static>>>>>()
            == size_of::<Option<storage::Shared<resident::State<'static>>>>()
    );
    assert!(size_of::<NonEmpty<storage::Shared>>() == size_of::<storage::Shared>());
    assert!(align_of::<NonEmpty<storage::Shared>>() == align_of::<storage::Shared>());
    assert!(size_of::<Option<NonEmpty<storage::Shared>>>() == size_of::<Option<storage::Shared>>());
    assert!(
        size_of::<NonEmpty<buffer::View<'static, storage::Shared>>>()
            == size_of::<buffer::View<'static, storage::Shared>>()
    );
};
