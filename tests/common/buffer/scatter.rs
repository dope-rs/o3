//! Borrowed scatter fixtures.

use std::{cell::Cell, io, mem::MaybeUninit, num::NonZero, ptr};

use o3::{
    alloc,
    buffer::{
        self, hold,
        pool::pattern,
        resident,
        segments::{self, queue},
        storage::{self, Shared},
        write::{self, Init as _, Sink as _, measured},
    },
    depot::capacity::Count,
    mem::{self, credit},
};

type Pool<'d> = segments::raw::Header<storage::NonEmpty<Shared<resident::State<'d>>>>;

#[derive(Debug)]
pub enum Build {
    Allocation(alloc::Error),
    Queue(queue::Error),
    Empty,
    Lane(segments::Error),
    Projection(queue::RetainError),
}

impl Scatter {
    const FULL: credit::Error = credit::Error {
        requested: NonZero::<usize>::MIN,
        available: 0,
    };
    pub const NO_NODE: segments::Error = segments::Error::SegmentCap(Self::FULL);
    pub const NO_CHAIN: segments::Error = segments::Error::ChainCap(Self::FULL);
    pub const ONE_SHORT: segments::Error = segments::Error::SegmentCap(credit::Error {
        requested: NonZero::<usize>::MIN.saturating_add(1),
        available: 1,
    });

    pub fn metadata<'d>(
        segments: usize,
        chains: usize,
    ) -> Result<mem::raw::Owner<Pool<'d>>, alloc::Error> {
        Pool::try_new(segments::Plan { segments, chains })
    }

    pub fn copied<const N: usize>(parts: [&[u8]; N]) -> Result<[Shared; N], storage::AllocError> {
        let mut owners = [const { Shared::new() }; N];
        for (owner, part) in owners.iter_mut().zip(parts) {
            *owner = Shared::try_copy(part)?;
        }
        Ok(owners)
    }

    pub fn ranges<'d>(
        input: Shared<resident::State<'d>>,
        spans: &[(u16, u16)],
        len: usize,
    ) -> Result<Option<segments::raw::Data<'d>>, super::PageError> {
        let selected =
            hold::raw::Set::try_new(input, spans, len).map_err(mem::Rejected::discard)?;
        Ok(selected.try_retain().map_err(mem::Rejected::discard)?)
    }

    pub fn fifo<T: buffer::raw::Retained>(
        bytes: u32,
        slots: u32,
        owners: impl IntoIterator<Item = T>,
    ) -> Result<queue::Fifo<T>, Build> {
        let capacity = queue::Capacity::new(Count::new(bytes), Count::new(slots));
        let mut queue = queue::Fifo::try_with(capacity).map_err(Build::Allocation)?;
        for owner in owners {
            queue
                .try_push(owner)
                .map_err(|e| Build::Queue(e.discard()))?;
        }
        Ok(queue)
    }

    pub fn lane<'p, 'd>(
        pool: &'p Pool<'d>,
        owners: impl IntoIterator<Item = Shared<resident::State<'d>>>,
    ) -> Result<segments::raw::Lane<'d, &'p Pool<'d>>, Build> {
        let mut lane = segments::raw::Lane::new(pool);
        for owner in owners {
            let run = storage::NonEmpty::try_new(owner).map_err(|_| Build::Empty)?;
            lane.try_push(run).map_err(|e| Build::Lane(e.discard()))?;
        }
        Ok(lane)
    }

    pub fn held<'d>(
        pool: &Pool<'d>,
        parts: &[&'d [u8]],
    ) -> Result<segments::raw::Retained<'d>, Build> {
        let owners = parts
            .iter()
            .copied()
            .map(Shared::<resident::State<'d>>::from);
        let queue = Self::fifo(64, 4, owners)?;
        pool.try_bound(
            &queue.prefix(usize::MAX),
            &hold::Retention::default(),
            hold::Policy::new(0, usize::MAX),
        )
        .map_err(Build::Projection)
    }
}

pub struct Source<'a>(pub &'a [u8], pub &'a Cell<Option<usize>>);

// SAFETY: the source retains the exact immutable bytes it writes, and writes
// the complete prefix without reading or retaining the destination.
unsafe impl buffer::raw::Initializer for &Source<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    unsafe fn initialize(self, target: &mut write::Output) {
        crate::common::bump(self.1);
        assert_eq!(target.len(), self.0.len());
        // SAFETY: the caller admits this exact length in a disjoint destination.
        unsafe {
            target
                .as_mut_ptr()
                .copy_from_nonoverlapping(self.0.as_ptr(), self.0.len())
        };
    }
}

pub struct Pair;

// SAFETY: the two immutable fragments write at most four bytes.
unsafe impl buffer::raw::Initializer<usize> for Pair {
    fn len(&self) -> usize {
        5
    }

    unsafe fn initialize(self, target: &mut write::Output) -> usize {
        let start = target.as_mut_ptr().cast::<MaybeUninit<u8>>();
        let mut out = unsafe { write::raw::Cursor::output(target) };
        let Ok(()) = out.write_pair(b"ab", b"cd");
        out.written(start)
    }
}

pub struct Nested<'a>(pub &'a Cell<Option<usize>>);

// SAFETY: the admitted extent equals Pair's unchanged length, and the nested
// writer retains that exclusive loan until it reports Pair's four-byte progress.
unsafe impl buffer::raw::Initializer<usize> for Nested<'_> {
    fn len(&self) -> usize {
        5
    }

    unsafe fn initialize(self, target: &mut write::Output) -> usize {
        crate::common::bump(self.0);
        let mut out = write::raw::Slice::output(target);
        let Ok(()) = out.try_init(Pair) else {
            unreachable!("capacity")
        };
        out.into_mut().len()
    }
}

pub struct Placed<'a> {
    pub body: Source<'a>,
    pub tail: &'a [u8],
    pub slack: usize,
}

unsafe impl buffer::raw::Initializer<usize> for Placed<'_> {
    fn len(&self) -> usize {
        self.body.0.len() + self.tail.len() + self.slack
    }

    unsafe fn initialize(self, target: &mut write::Output) -> usize {
        let start = target.as_mut_ptr().cast::<MaybeUninit<u8>>();
        let mut out = unsafe { write::raw::Cursor::output(target) };
        let Ok(()) = out.try_init(&self.body);
        let Ok(()) = out.write_slice(self.tail);
        out.written(start)
    }
}

pub struct Offer<'a> {
    pub chunks: Option<&'a [&'a [u8]]>,
    pub original: Option<&'a [io::IoSlice<'a>]>,
    pub result: Result<usize, io::ErrorKind>,
}

impl io::Write for Offer<'_> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        unreachable!("scalar")
    }

    fn write_vectored(&mut self, slices: &[io::IoSlice<'_>]) -> io::Result<usize> {
        let Some(chunks) = self.chunks.take() else {
            unreachable!("repeated")
        };
        if let Some(original) = self.original {
            assert!(ptr::eq(slices, original));
        }
        assert!(slices.iter().map(|s| &s[..]).eq(chunks.iter().copied()));
        self.result.map_err(io::Error::from)
    }

    fn flush(&mut self) -> io::Result<()> {
        unreachable!("flush")
    }
}

pub struct Reported<'a>(pub &'a [u8], pub usize);

impl buffer::raw::Chunks for Reported<'_> {
    type Cursor<'a>
        = &'a [u8]
    where
        Self: 'a;

    fn len(&self) -> usize {
        self.1
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        self.0
    }
}

pub struct Scatter;

impl measured::Literal for Scatter {
    const BYTES: &'static [u8] = b"DATA";
}

impl measured::Format for Scatter {
    const PREFIX: u8 = b'#';
    const END: [u8; 2] = *b"\r\n";
}

pub struct Record<const MAX: usize>;

impl<const MAX: usize> pattern::Bound for Record<MAX> {
    const MAX: usize = MAX;
}

impl<const MAX: usize> pattern::Template for Record<MAX> {
    const PREFIX: &'static [u8] = b"[";
    const BEFORE: &'static [u8] = b"(";
    const AFTER: &'static [u8] = b")";
    const SUFFIX: &'static [u8] = b"]";
    const TRAILER: &'static [u8] = b".";
}
