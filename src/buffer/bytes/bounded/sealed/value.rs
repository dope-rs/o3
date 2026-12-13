use std::{array, borrow::Borrow, mem::MaybeUninit, num::NonZero, ops};

use crate::buffer::Accounted;
use provided::account;

use crate::{
    base::num::bounded,
    buffer,
    buffer::{
        bytes::bounded::{MAX, Rejected, Source},
        pool, resident, storage,
        storage::{inline, provided, range},
        write::{self, consume},
    },
    mem::{self, rc},
};

#[derive(Debug, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct Value<T, const LIMIT: usize = MAX>(pub(in crate::buffer) T);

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

impl<'a> TryFrom<&'a mut [MaybeUninit<u8>]> for Value<&'a mut write::Output> {
    type Error = bounded::Overflow<{ MAX as u32 }>;

    fn try_from(value: &'a mut [MaybeUninit<u8>]) -> Result<Self, Self::Error> {
        bounded::raw::U32::<0, { MAX as u32 }>::try_usize(value.len())?;
        Ok(Self(write::Output::from_mut(value)))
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
        bytes.view().len()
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
        Ok(Value(buffer::View::new(self.0).try_get(range)?.as_slice()))
    }
}

impl Source for Value<&[u8]> {}

impl<const MAX: usize> Clone for Value<&[u8], MAX> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<const MAX: usize> Copy for Value<&[u8], MAX> {}

impl<'a, const MAX: usize> TryFrom<&'a [u8]> for Value<&'a [u8], MAX> {
    type Error = consume::Error;

    fn try_from(bytes: &'a [u8]) -> Result<Self, Self::Error> {
        consume::Error::check(bytes.len(), MAX)?;
        Ok(Self(bytes))
    }
}

impl<'a, const MAX: usize, const CAP: usize, M> From<&'a pool::Cursor<pool::Width<CAP>, M>>
    for Value<&'a [u8], MAX>
{
    fn from(cursor: &'a pool::Cursor<pool::Width<CAP>, M>) -> Self {
        const { assert!(CAP <= MAX) }
        Self(cursor.as_ref())
    }
}

impl<'a, const MAX: usize> Value<&'a [u8], MAX> {
    pub const fn len<const END: u32>(&self) -> bounded::raw::U32<0, END> {
        const { assert!(MAX <= END as usize) };
        unsafe { bounded::raw::U32::from_proven(self.0.len() as u32) }
    }

    #[must_use]
    pub const fn prefix(bytes: &'a [u8]) -> Self {
        Self(match bytes.split_at_checked(MAX) {
            Some((head, _)) => head,
            None => bytes,
        })
    }

    #[must_use]
    pub const fn as_slice(&self) -> &'a [u8] {
        self.0
    }

    pub fn split_first(self) -> Option<(&'a u8, Self)> {
        let (head, tail) = self.0.split_first()?;
        Some((head, Self(tail)))
    }

    pub fn split_once(self, byte: u8) -> Option<(Self, Self)> {
        let mut parts = self.0.splitn(2, |&value| value == byte);
        Some((Self(parts.next()?), Self(parts.next()?)))
    }
}

impl<'a, const MAX: usize> From<buffer::raw::Chunk<'a, MAX>> for Value<&'a [u8], MAX> {
    fn from(chunk: buffer::raw::Chunk<'a, MAX>) -> Self {
        Self(chunk.bytes())
    }
}

impl<'a, const MAX: usize> From<&'a [u8; MAX]> for Value<&'a [u8], MAX> {
    fn from(bytes: &'a [u8; MAX]) -> Self {
        Self(bytes)
    }
}

impl<'a, const MAX: usize> From<&'a array::IntoIter<u8, MAX>> for Value<&'a [u8], MAX> {
    fn from(bytes: &'a array::IntoIter<u8, MAX>) -> Self {
        Self(bytes.as_slice())
    }
}

impl<'a, const MAX: usize> From<&'a inline::Bytes<MAX>> for Value<&'a [u8], MAX> {
    fn from(bytes: &'a inline::Bytes<MAX>) -> Self {
        Self(bytes.as_ref())
    }
}

const _: () = {
    assert!(size_of::<Value<&'static [u8], 1>>() == size_of::<&'static [u8]>());
    assert!(align_of::<Value<&'static [u8], 1>>() == align_of::<&'static [u8]>());
    assert!(size_of::<Value<&[u8]>>() == 2 * size_of::<usize>());
    assert!(size_of::<Value<Accounted<'static>>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Value<Accounted<'static>>>>() == 3 * size_of::<usize>());
};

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

impl<T: AsRef<[u8]>> Value<T> {
    pub fn view(&self) -> Value<&[u8]> {
        Value(self.0.as_ref())
    }
}

impl<T> Source for buffer::View<'_, Value<T>> {}

impl<'a, T> buffer::View<'a, Value<T>> {
    pub(in crate::buffer) fn into_inner(self) -> buffer::View<'a, T> {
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
