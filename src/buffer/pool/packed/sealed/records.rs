use crate::{
    alloc,
    buffer::{
        self,
        pool::{
            self, owners,
            packed::{Error, Fault, Grow, LEN, Record, Value, sealed::field::Field},
        },
        storage,
        write::{SpareExt as _, consume, edit},
    },
};

#[repr(transparent)]
#[derive(Debug, PartialEq, Eq)]
pub struct Records<S, const N: usize = 0, const TAG: u32 = 0>(
    pub(in crate::buffer::pool::packed) S,
);

#[derive(Clone, Copy, Debug)]
pub struct Iter<'a, const TAG: u32 = 0>(pub(in crate::buffer::pool::packed) &'a [u8]);

fn lengths(prefix: &[u8; LEN]) -> [u32; 2] {
    unsafe { prefix.as_ptr().cast::<[u32; 2]>().read_unaligned() }
}

impl<S, const N: usize, const TAG: u32> Records<S, N, TAG> {
    pub fn into_inner(self) -> S {
        self.0
    }
}

impl<S: AsRef<[u8]>, const N: usize, const TAG: u32> AsRef<[u8]> for Records<S, N, TAG> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<const N: usize, const TAG: u32>
    Records<pool::Span<owners::Plain, pool::Owned, pool::Frozen>, N, TAG>
{
    pub fn retain(self) -> Records<storage::Shared, N, TAG> {
        Records(self.0.into_shared())
    }
}

impl<S: buffer::raw::Source, const N: usize> Records<S, N> {
    pub fn try_from(source: S) -> Result<Self, Fault> {
        let bytes = source.as_ref();
        let mut rest = bytes.strip_prefix(&[0; N]).ok_or(Fault::Start {
            available: bytes.len(),
        })?;
        while !rest.is_empty() {
            let offset = bytes.len() - rest.len();
            let (header, payload) = rest.split_first_chunk::<LEN>().ok_or(Fault::Header {
                offset,
                available: rest.len(),
            })?;
            if header[8] > 1 {
                return Err(Fault::Flag {
                    offset,
                    value: header[8],
                });
            }
            let [name, value] = lengths(header);
            let required = name as usize + value as usize;
            rest = payload.get(required..).ok_or(Fault::Payload {
                offset,
                required,
                available: payload.len(),
            })?;
        }
        Ok(Self(source))
    }
}

unsafe impl<S: buffer::raw::Source, const N: usize, const TAG: u32> buffer::raw::Source
    for Records<S, N, TAG>
{
}

unsafe impl<S: buffer::raw::Freeze, const N: usize, const TAG: u32> buffer::raw::Freeze
    for Records<S, N, TAG>
{
    type Output = Records<S::Output, N, TAG>;

    fn freeze(self) -> Self::Output {
        Records(self.0.freeze())
    }
}

impl<S: buffer::raw::Source, const N: usize, const TAG: u32> Records<S, N, TAG> {
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        let field = self.iter().find(|field| field.name == name)?;
        Some(field.value)
    }

    pub fn iter(&self) -> Iter<'_, TAG> {
        Iter(unsafe { self.as_ref().get_unchecked(N..) })
    }
}

impl<'a, const TAG: u32> Iterator for Iter<'a, TAG> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        unsafe {
            let (header, payload) = self.0.split_at_unchecked(LEN);
            let prefix = &*header.as_ptr().cast::<[u8; LEN]>();
            let [wire, len] = lengths(prefix);
            let (name, bytes) = payload.split_at_unchecked((wire & !TAG) as usize);
            let (value, rest) = bytes.split_at_unchecked(len as usize);
            self.0 = rest;
            Some(Record {
                name,
                value,
                flag: prefix[8] != 0,
                tag: wire & TAG != 0,
            })
        }
    }
}

type Append<'a, 's> = pool::Append<'a, owners::Measured<([u8; LEN], [&'s [u8]; 4])>>;

impl<const N: usize> Records<pool::Span, N> {
    pub fn owner(&self) -> &pool::Span {
        &self.0
    }

    pub fn try_new(mut lease: pool::Span) -> Result<Self, consume::Error> {
        lease.truncate(0);
        lease.try_append(&[0; N])?.commit();
        Ok(Self(lease))
    }

    pub fn try_append<'a, 's>(
        &'a mut self,
        [n1, n2]: [&'s [u8]; 2],
        [v1, v2]: [&'s [u8]; 2],
        flag: bool,
    ) -> Result<Append<'a, 's>, Error> {
        let input = owners::Measured::try_record([n1, n2, v1, v2], flag)?;
        let room = buffer::raw::Exclusive::remaining(&self.0);
        pool::Append::try_admit(room, &mut self.0, input).map_err(Error::Write)
    }

    pub fn try_field(&mut self) -> Result<Field<'_>, Error> {
        let output = edit::Edit::try_new(self.0.spare(), &[0; LEN]).map_err(Error::Write)?;
        Ok(Field(output))
    }
}

impl Records<Vec<u8>> {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn try_with(capacity: usize) -> Result<Self, alloc::Error> {
        Ok(Self(alloc::Global.try_vec(capacity)?))
    }

    pub fn try_entry(&mut self, name: &[u8], value: usize, flag: bool) -> Result<Value<'_>, Grow> {
        Value::try_new(&mut self.0, name, value, flag)
    }
}

impl Default for Records<Vec<u8>> {
    fn default() -> Self {
        Self::new()
    }
}
