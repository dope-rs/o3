use std::{borrow::Borrow, mem::MaybeUninit, num::NonZero, ops};

use crate::buffer::{Accounted, bytes};
use hold::limits;
use provided::account;

use crate::{
    base::num::bounded,
    buffer,
    buffer::{
        bytes::bounded::{MAX, Rejected, Source},
        hold, resident, storage,
        storage::{provided, range},
        write::consume,
    },
    mem::{self, rc, slot},
};

/// Value whose stable extent fits a signed 32-bit count.
///
/// Admission requires an extent stable through shared access.
#[derive(Debug)]
#[repr(transparent)]
pub struct Value<T>(pub(in crate::buffer) T);

impl<const N: usize> Value<[u8; N]> {
    pub const fn new(value: [u8; N]) -> Self {
        const { assert!(N <= MAX) };
        Self(value)
    }
}

impl<T: buffer::raw::Source> Value<T> {
    pub fn try_new(value: T) -> Result<Self, Rejected<T>> {
        if bounded::raw::U32::<0, { MAX as u32 }>::try_usize(value.as_ref().len()).is_err() {
            return Err(Rejected::new(value));
        }
        Ok(Self(value))
    }
}

impl<'a> TryFrom<&'a mut [MaybeUninit<u8>]> for Value<&'a mut [MaybeUninit<u8>]> {
    type Error = bounded::Overflow<{ MAX as u32 }>;

    fn try_from(value: &'a mut [MaybeUninit<u8>]) -> Result<Self, Self::Error> {
        bounded::raw::U32::<0, { MAX as u32 }>::try_usize(value.len())?;
        Ok(Self(value))
    }
}

impl<'d, B, L: provided::raw::Layout>
    Value<provided::raw::Slice<B, provided::raw::Owner<'d, provided::raw::Open, L>>>
{
    pub fn bill<A: provided::raw::Bill>(
        self,
    ) -> Value<provided::raw::Slice<B, provided::raw::Owner<'d, A, L>>> {
        Value(self.0.bill())
    }
}

impl<'d, L: provided::raw::Layout>
    Value<storage::Shared<provided::raw::Owner<'d, provided::raw::Open, L>>>
{
    pub fn bill<A: provided::raw::Bill>(
        self,
    ) -> Value<storage::Shared<provided::raw::Owner<'d, A, L>>> {
        Value(self.0.bill())
    }
}

impl<'d, A: provided::raw::Bill, L: provided::raw::Layout> provided::Mutable<'d>
    for Value<provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, A, L>>>
{
    type Payer = A::Payer;
    type Account = Value<Accounted<'d, L>>;
    type Prefix<'a>
        = Value<provided::raw::Slice<&'a mut [u8], &'a provided::raw::Owner<'d, A, L>>>
    where
        Self: 'a;

    fn try_take(&mut self, amount: NonZero<usize>) -> Result<Self::Prefix<'_>, consume::Error> {
        Ok(Value(self.0.try_take(amount)?))
    }
}

impl<T: buffer::raw::Mutable> AsMut<[u8]> for Value<T> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.as_mut()
    }
}

impl<'d, A, L: provided::raw::Layout>
    From<Value<provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, A, L>>>>
    for Value<storage::Shared<provided::raw::Owner<'d, A, L>>>
{
    fn from(
        bytes: Value<provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, A, L>>>,
    ) -> Self {
        Value(bytes.0.into_shared())
    }
}

impl<T> Borrow<T> for Value<T> {
    fn borrow(&self) -> &T {
        &self.0
    }
}

impl<T> Value<T> {
    /// Transfers storage while preserving its admitted extent.
    pub fn into_storage<U>(self) -> Value<U>
    where
        T: mem::raw::Convert<U>,
    {
        Value(mem::raw::Convert::into(self.0))
    }

    /// Seals the original producer's extent proof into its bytes.
    pub fn from_raw(proof: super::raw::Input<T>) -> Self {
        Self(proof.into_inner())
    }

    #[must_use]
    pub fn into_inner(self) -> T {
        self.0
    }
}

const _: () = assert!(size_of::<Value<[u8; 1]>>() == 1);

impl<T: AsRef<[u8]>> AsRef<[u8]> for Value<T> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<T: AsRef<[u8]>> From<&Value<T>> for bounded::raw::U32<0, { MAX as u32 }> {
    fn from(bytes: &Value<T>) -> Self {
        let Value(storage) = bytes;
        bytes::Prefix::<MAX>(storage.as_ref()).len()
    }
}

impl<T: buffer::Residency> buffer::Residency for Value<T> {
    fn resident(&self) -> usize {
        self.0.resident()
    }
}

impl<'d, A: provided::raw::Bill, L: provided::raw::Layout> provided::Frozen<'d>
    for Value<storage::Shared<provided::raw::Owner<'d, A, L>>>
{
    type Payer = A::Payer;
    type Account = Value<Accounted<'d, L>>;

    fn try_account(
        &self,
        budget: resident::Budget<'d, A::Payer>,
    ) -> Result<Self::Account, account::Cause> {
        Ok(Value(self.0.try_account(budget)?))
    }
}

impl<'d, A: provided::raw::Bill, L: provided::raw::Layout>
    Value<storage::Shared<provided::raw::Owner<'d, A, L>>>
{
    pub fn try_get(
        &self,
        range: ops::Range<usize>,
        budget: resident::Budget<'d, A::Payer>,
    ) -> Result<Value<Accounted<'d, L>>, account::Error> {
        Ok(Value(self.0.try_get(range, budget)?))
    }
}

impl<L: provided::raw::Layout> Default for Value<Accounted<'_, L>> {
    fn default() -> Self {
        Value(Accounted::<'_, L>::new())
    }
}

impl<L: provided::raw::Layout> Value<Accounted<'_, L>> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Value(self.0.try_clone()?))
    }

    pub fn project(
        self,
        range: ops::Range<usize>,
    ) -> Result<Self, mem::Rejected<Self, range::Error>> {
        match self.0.project(range) {
            Ok(value) => Ok(Value(value)),
            Err(rejected) => {
                let (value, error) = rejected.into_parts();
                Err(mem::Rejected::new(Value(value), error))
            }
        }
    }
}

impl Value<&[u8]> {
    pub fn try_get(&self, range: ops::Range<usize>) -> Result<Self, range::Error> {
        Ok(Value(
            self.0
                .get(range.clone())
                .ok_or_else(|| range::Error::new(range, self.0.len()))?,
        ))
    }
}

impl Source for Value<&[u8]> {}

const _: () = {
    assert!(size_of::<Value<&[u8]>>() == 2 * size_of::<usize>());
    assert!(size_of::<Value<Accounted<'static>>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Value<Accounted<'static>>>>() == 3 * size_of::<usize>());
};

// SAFETY: this selected bounded slice copies its bytes without retaining a source edge.
// Its original copy initializer writes the same destination once after successful admission.
unsafe impl<'d> hold::raw::Retain<'d> for Value<&[u8]> {
    type Payer = resident::Any;

    fn try_copy<'p, T: From<storage::Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        Ok(storage::Owned::try_copy(&view, budget, out)?)
    }
}

// SAFETY: the transparent bound preserves its original immutable owner and exact selection.
// The same destination loan is delegated unchanged to the original initializer.
unsafe impl<'d, O> hold::raw::Retain<'d> for Value<storage::Shared<O>>
where
    storage::Shared<O>: hold::raw::Retain<'d>,
{
    type Payer = <storage::Shared<O> as hold::raw::Retain<'d>>::Payer;

    fn try_copy<'p, T: From<storage::Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        Ok(storage::Owned::try_copy(&view, budget.any(), out)?)
    }

    fn try_retain<
        'p,
        T: From<storage::Shared<hold::Owner<'d>>> + From<storage::Owned<resident::Budget<'d>>>,
        B,
    >(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        hold::raw::Retain::try_retain(view.into_inner(), budget, out)
    }

    fn try_share<'p, T: From<storage::Shared<hold::Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<
        ops::ControlFlow<slot::Vacant<'p, T, B>, slot::Occupied<'p, T, B>>,
        mem::Rejected<slot::Vacant<'p, T, B>, hold::Error>,
    > {
        hold::raw::Retain::try_share(view.into_inner(), budget, limit, out)
    }
}

impl<'a, 'd, A: provided::raw::Bill, L: provided::raw::Layout> provided::Mutable<'d>
    for Value<provided::raw::Slice<&'a mut [u8], &'a provided::raw::Owner<'d, A, L>>>
{
    type Payer = A::Payer;
    type Account = Value<Accounted<'d, L>>;
    type Prefix<'b>
        = Self
    where
        Self: 'b;

    fn try_take(&mut self, amount: NonZero<usize>) -> Result<Self::Prefix<'_>, consume::Error> {
        Ok(Self(self.0.try_take(amount)?))
    }
}

impl<'a, 'd, A: provided::raw::Bill, L: provided::raw::Layout> provided::Frozen<'d>
    for Value<provided::raw::Slice<&'a [u8], &'a provided::raw::Owner<'d, A, L>>>
{
    type Payer = A::Payer;
    type Account = Value<Accounted<'d, L>>;

    fn try_account(
        &self,
        budget: resident::Budget<'d, A::Payer>,
    ) -> Result<Self::Account, account::Cause> {
        Ok(Value(self.0.try_account(budget)?))
    }
}

const _: () = {
    type Prefix<'a, B> =
        Value<provided::raw::Slice<B, &'a provided::raw::Owner<'a, provided::raw::Open>>>;
    assert!(size_of::<Prefix<'_, &mut [u8]>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Prefix<'_, &mut [u8]>>>() == 3 * size_of::<usize>());
    assert!(size_of::<Prefix<'_, &[u8]>>() == 3 * size_of::<usize>());
    assert!(size_of::<Result<Prefix<'_, &mut [u8]>, consume::Error>>() == 3 * size_of::<usize>());
};

impl<'a, 'd, A, L: provided::raw::Layout>
    From<Value<provided::raw::Slice<&'a mut [u8], &'a provided::raw::Owner<'d, A, L>>>>
    for Value<provided::raw::Slice<&'a [u8], &'a provided::raw::Owner<'d, A, L>>>
{
    fn from(
        prefix: Value<provided::raw::Slice<&'a mut [u8], &'a provided::raw::Owner<'d, A, L>>>,
    ) -> Self {
        Value(prefix.0.into())
    }
}

impl<T: AsRef<[u8]>> Value<T> {
    pub fn view(&self) -> Value<&[u8]> {
        Value(self.0.as_ref())
    }
}

impl<T> Source for buffer::View<'_, Value<T>> {}

impl<'a, T> buffer::View<'a, Value<T>> {
    fn into_inner(self) -> buffer::View<'a, T> {
        buffer::View {
            source: &self.source.0,
            proof: self.proof,
        }
    }
}

impl<'d, L: provided::raw::Layout> buffer::View<'_, Value<Accounted<'d, L>>> {
    pub fn try_retain(self) -> Result<Value<Accounted<'d, L>>, rc::Error> {
        Ok(Value(self.into_inner().try_retain()?))
    }
}

const _: () = {
    assert!(
        size_of::<
            buffer::View<'_, Value<storage::Shared<provided::raw::Owner<'_, provided::raw::Open>>>>,
        >() == 3 * size_of::<usize>()
    );
};
