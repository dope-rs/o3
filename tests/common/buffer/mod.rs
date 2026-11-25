use std::{cell::Cell, collections, marker, ops};

use o3::{
    buffer::{
        self,
        bytes::scope,
        raw::Chunks as _,
        resident::{
            self,
            staging::{self, reserve},
        },
        segments,
        storage::{self, range},
        write::{
            Sink as _,
            consume::{self, Consume},
        },
    },
    mem::{self, rc},
};

pub mod domain;
pub mod pool;
pub mod provided;
pub mod scatter;

pub struct Bounds<'a> {
    pub range: (ops::Bound<usize>, ops::Bound<usize>),
    pub calls: &'a Cell<u16>,
}

impl ops::RangeBounds<usize> for Bounds<'_> {
    fn start_bound(&self) -> ops::Bound<&usize> {
        self.calls.set(self.calls.get() * 10 + 1);
        self.range.0.as_ref()
    }

    fn end_bound(&self) -> ops::Bound<&usize> {
        self.calls.set(self.calls.get() * 10 + 2);
        self.range.1.as_ref()
    }
}

impl Drop for Bounds<'_> {
    fn drop(&mut self) {
        self.calls.set(self.calls.get() * 10 + 3);
    }
}

pub struct Selected<'id> {
    range: ops::Range<usize>,
    brand: marker::PhantomData<*mut &'id ()>,
}

impl<'id> Selected<'id> {
    pub fn try_new(
        source: &scope::Owner<'id, resident::Shared<'_>>,
        range: ops::Range<usize>,
    ) -> Result<Self, range::Error> {
        source.view().try_get(range.clone())?;
        Ok(Self {
            range,
            brand: marker::PhantomData,
        })
    }
}

// SAFETY: admission binds this exact range to the concrete immutable Shared
// source. The invariant identity admits only unchanged views and full clones.
unsafe impl<'id> scope::raw::Select<'id> for Selected<'id> {
    fn bounds(self) -> ops::Range<usize> {
        self.range
    }
}

#[derive(PartialEq, Eq)]
pub enum Reject {
    Requested,
}

pub struct Redirect {
    pub source: [u8; 3],
    pub target: storage::Shared,
}

impl Consume for Redirect {
    fn remaining(&self) -> usize {
        self.source.len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        self.target.try_consume(amount)
    }

    fn consume_max(&mut self, max: usize) -> usize {
        self.target.consume_max(max)
    }
}

pub fn try_bytes<T: buffer::raw::Segment>(
    chain: &segments::Chain<T>,
) -> Result<Vec<u8>, collections::TryReserveError> {
    use o3::buffer::raw::Scatter as _;

    let mut output = Vec::new();
    output.try_reserve_exact(chain.len())?;
    for chunk in chain.chunks().take_bytes(usize::MAX) {
        output.extend_from_slice(chunk.bytes());
    }
    Ok(output)
}

#[derive(Debug)]
pub enum Error {
    Allocation(storage::AllocError),
    Empty(storage::Shared),
    References(rc::Error),
    Insert(mem::Rejected<storage::NonEmpty<storage::Shared>, segments::Error>),
    Shape(segments::Shape<storage::Shared>),
}

pub fn try_item(bytes: &[u8]) -> Result<storage::NonEmpty<storage::Shared>, Error> {
    let owner = storage::Shared::try_copy(bytes).map_err(Error::Allocation)?;
    storage::NonEmpty::try_new(owner).map_err(|empty| Error::Empty(empty.into_parts().0))
}

pub struct FailingSequence(pub [u8; 3]);

// SAFETY: allocation failure or the terminal error follows at most three one-byte owners.
unsafe impl buffer::raw::Sequence<storage::Shared> for FailingSequence {
    type Error = Error;

    fn totals(&self) -> &segments::Totals {
        &const {
            segments::Totals {
                count: std::num::NonZero::new(3).unwrap(),
                len: 3,
                resident: 3,
            }
        }
    }

    fn owners(&self) -> impl Iterator<Item = Result<storage::NonEmpty<storage::Shared>, Error>> {
        self.0
            .into_iter()
            .map(|byte| try_item(&[byte]))
            .chain(std::iter::once_with(|| {
                Err(Error::Empty(storage::Shared::new()))
            }))
    }
}

pub fn try_many(
    pool: &segments::Pool<storage::Shared>,
) -> Result<segments::Many<storage::Shared>, Error> {
    let mut chain = pool.try_chain().map_err(Error::References)?;
    for bytes in [b"first".as_slice(), b"second"] {
        chain.try_insert(try_item(bytes)?).map_err(Error::Insert)?;
    }
    match chain.into_shape() {
        segments::Shape::Many(many) => Ok(many),
        shape => Err(Error::Shape(shape)),
    }
}

pub fn try_fill<'a>(
    chain: &mut segments::Chain<resident::Shared<'a>>,
    values: &[&'a [u8]],
) -> Result<(), mem::Rejected<storage::NonEmpty<resident::Shared<'a>>, segments::Error>> {
    for value in values {
        chain.try_push(resident::Shared::from(*value))?;
    }
    Ok(())
}

pub struct Counted {
    pub bytes: [u8; 3],
    pub reads: Cell<Option<usize>>,
}

impl buffer::Source for Counted {
    type View<'input>
        = &'input [u8]
    where
        Self: 'input;

    fn remaining(&self) -> usize {
        self.bytes.len()
    }
}

impl buffer::Cursor for Counted {
    fn try_get<'input>(
        &'input self,
        range: ops::Range<usize>,
    ) -> Result<Self::View<'input>, range::Error> {
        self.as_ref().try_get(range)
    }
}

impl AsRef<[u8]> for Counted {
    fn as_ref(&self) -> &[u8] {
        crate::common::bump(&self.reads);
        &self.bytes
    }
}

/// Local staging geometry and initialized bytes, independent of execution scope.
pub struct Local(pub staging::Layout);

impl Local {
    pub fn try_new() -> Result<Self, staging::Error> {
        let plan = staging::Plan::new(1, 8)?;
        staging::Layout::new(1, plan, 0, 12).map(Self)
    }

    pub fn try_buf<'d>(
        &self,
        budget: &resident::Budget<'d>,
    ) -> Result<staging::Buf<'d>, reserve::Error> {
        let pool = staging::Pool::try_new(budget, self.0).map_err(reserve::Error::Resident)?;
        let mut buf = staging::Buf::try_from(&pool)
            .map_err(resident::AllocError::Retain)
            .map_err(reserve::Error::Resident)?;
        buf.try_reserve(4)?;
        buf.write_slice(b"abcd")?;
        Ok(buf)
    }
}
