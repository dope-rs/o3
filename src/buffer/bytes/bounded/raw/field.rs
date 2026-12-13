use crate::alloc;

pub struct Field<B, const START: usize, const PREFIX: usize, T = ()> {
    source: B,
    end: u32,
    data: T,
}

impl<'a, const START: usize, const PREFIX: usize, T: Copy> Field<&'a [u8], START, PREFIX, T> {
    pub fn try_new(source: &'a [u8], end: u32, data: T) -> Option<Self> {
        const { assert!(START < u32::MAX as usize && PREFIX < u32::MAX as usize - START) }
        let field = source.get(START..end as usize)?;
        (field.len() > PREFIX).then_some(Self { source, end, data })
    }

    pub const fn data(&self) -> T {
        self.data
    }

    pub fn try_copy(&self) -> Result<Field<Box<[u8]>, START, PREFIX>, alloc::Exhausted> {
        Ok(Field {
            source: alloc::Global.try_copy(self.source)?,
            end: self.end,
            data: (),
        })
    }
}

impl<B: AsRef<[u8]>, const START: usize, const PREFIX: usize, T> Field<B, START, PREFIX, T> {
    pub fn parts(&self) -> (&[u8], &[u8], &[u8; PREFIX]) {
        let source = self.source.as_ref();
        let field = unsafe { source.get_unchecked(START..self.end as usize) };
        (source, field, unsafe { &*field.as_ptr().cast() })
    }
}

const _: () = {
    assert!(size_of::<Field<Box<[u8]>, 2, 24>>() == 3 * size_of::<usize>());
    assert!(size_of::<Field<&[u8], 2, 24, u32>>() == 3 * size_of::<usize>());
};
