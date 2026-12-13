use crate::buffer::{
    self,
    pool::{
        self, CreateError, LayoutError,
        owners::{self, Measured},
        sealed,
    },
    write::{self, SpareExt as _, consume::Error},
};

type Lease<'p> = pool::Span<owners::Plain, pool::Borrowed<'p>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tag {
    First,
    Second,
    Third,
}

#[repr(C)]
struct Header([u16; 3], Tag);

impl Header {
    fn encode(self) -> [u8; 8] {
        let [a, b] = self.0[0].to_ne_bytes();
        let [c, d] = self.0[1].to_ne_bytes();
        let [e, f] = self.0[2].to_ne_bytes();
        [a, b, c, d, e, f, self.1 as u8, 0]
    }
}

pub struct Sections<const MAX: u16>(pool::Pool);

pub struct Open<'p, const MAX: u16>(Lease<'p>);

pub struct Buf<'p, const MAX: u16, const PAIR: bool = false>(Section<'p>);

pub struct Section<'p> {
    bytes: Lease<'p>,
}

impl<const MAX: u16> Sections<MAX> {
    pub fn try_new(slots: usize, capacity: usize) -> Result<Self, CreateError> {
        if capacity > usize::from(MAX) {
            return Err(CreateError::Layout(LayoutError::CapTooWide));
        }
        pool::Pool::try_new(slots, capacity + size_of::<Header>()).map(Self)
    }

    pub fn pool(&self) -> &pool::Pool {
        &self.0
    }

    pub fn open(&self) -> Option<Open<'_, MAX>> {
        self.0.borrow().map(Open)
    }
}

impl<'p, const MAX: u16> Open<'p, MAX> {
    fn admit<const PAIR: bool, const N: usize>(
        self,
        tag: Tag,
        slices: [&[u8]; N],
    ) -> Result<Buf<'p, MAX, PAIR>, Error> {
        let room = self.0.capacity().get() as usize - size_of::<Header>();
        let input = Measured::try_slices(slices, room)?;
        let words = if PAIR {
            [slices[0].len() as u16, input.len() as u16, 0]
        } else {
            [0; 3]
        };
        let header = Header(words, tag).encode();
        let bytes = sealed::copy_in(self.0, &(header.as_slice(), input));
        Ok(Buf(Section { bytes }))
    }

    pub fn buffer(self, source: &[u8]) -> Result<Buf<'p, MAX>, Error> {
        self.admit(Tag::First, [source])
    }

    pub fn try_pair(
        self,
        first: &str,
        second: &str,
        tag: Tag,
    ) -> Result<Buf<'p, MAX, true>, Error> {
        self.admit(tag, [first.as_bytes(), second.as_bytes()])
    }
}

impl<const MAX: u16> write::Destination for Buf<'_, MAX> {
    fn writer(&mut self) -> &mut impl write::raw::Writer {
        &mut self.0.bytes
    }
}

impl<const MAX: u16> AsRef<[u8]> for Buf<'_, MAX> {
    fn as_ref(&self) -> &[u8] {
        self.0.split().1
    }
}

unsafe impl<const MAX: u16> buffer::raw::Source for Buf<'_, MAX> {}

impl<'p, const MAX: u16> Buf<'p, MAX> {
    pub fn seal(mut self, words: [u16; 3], tag: Tag) -> Section<'p> {
        let bytes = self.0.bytes.as_mut_slice();
        unsafe { bytes.get_unchecked_mut(..size_of::<Header>()) }
            .copy_from_slice(&Header(words, tag).encode());
        self.0
    }
}

impl<'p, const MAX: u16> Buf<'p, MAX, true> {
    pub fn spare(&mut self) -> write::raw::Spare<'_> {
        self.0.bytes.spare()
    }

    pub fn freeze(self) -> Section<'p> {
        self.0
    }
}

impl Section<'_> {
    fn split(&self) -> (&[u8], &[u8]) {
        unsafe {
            self.bytes
                .as_slice()
                .split_at_unchecked(size_of::<Header>())
        }
    }

    pub fn parts(&self) -> ([u16; 3], Tag, &[u8]) {
        let (prefix, suffix) = self.split();
        let Header(words, tag) = unsafe { prefix.as_ptr().cast::<Header>().read_unaligned() };
        (words, tag, suffix)
    }
}

const _: () = {
    assert!(size_of::<Header>() == 8);
    assert!(size_of::<Sections<1>>() == size_of::<usize>());
    assert!(size_of::<Open<'_, 1>>() == 2 * size_of::<usize>());
    assert!(size_of::<Buf<'_, 1>>() == 2 * size_of::<usize>());
    assert!(size_of::<Section<'_>>() == 2 * size_of::<usize>());
};
