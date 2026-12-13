use crate::{
    buffer::{
        self,
        bytes::bounded::Value,
        storage::sealed::{range, range_mut},
        write::{self, Append, consume},
    },
    depot::Bounds,
    mem::Rejected,
};

#[derive(Debug)]
pub struct Suffix<T = Vec<u8>, const N: usize = { usize::MAX }> {
    storage: T,
    start: usize,
}

impl Suffix {
    pub fn try_new(storage: Vec<u8>, start: usize) -> Result<Self, Rejected<Vec<u8>, Bounds>> {
        let capacity = storage.len();
        if start >= capacity {
            return Err(Rejected::new(
                storage,
                Bounds {
                    index: start,
                    capacity,
                },
            ));
        }
        Ok(Self { storage, start })
    }

    pub fn try_bounded(
        storage: Value<Vec<u8>>,
        start: usize,
    ) -> Result<Value<Self>, Rejected<Value<Vec<u8>>, Bounds>> {
        match Self::try_new(storage.into_inner(), start) {
            Ok(suffix) => Ok(Value(suffix)),
            Err(rejected) => {
                let (storage, error) = rejected.into_parts();
                Err(Rejected::new(Value(storage), error))
            }
        }
    }

    pub fn append(&mut self) -> Append<'_> {
        Append::new(&mut self.storage)
    }

    pub fn into_storage(self) -> Vec<u8> {
        self.storage
    }
}

impl<'a, const N: usize> Suffix<&'a mut write::raw::Grant, N> {
    pub fn try_start(storage: &'a mut write::raw::Grant) -> Result<Self, consume::Error> {
        consume::Error::check(storage.remaining() as usize, N)?;
        let start = storage.as_ref().len();
        Ok(Self { storage, start })
    }

    pub fn spare(&mut self) -> write::raw::Spare<'_, 0, Value<Vec<u8>>> {
        self.storage.spare()
    }
}

impl<T: AsRef<[u8]>, const N: usize> Suffix<T, N> {
    pub fn storage(&self) -> &[u8] {
        self.storage.as_ref()
    }

    pub fn view(&self) -> Value<&[u8], N> {
        let bytes = self.storage();
        Value(unsafe { range(bytes.as_ptr(), self.start, bytes.len() - self.start) })
    }
}

impl AsRef<[u8]> for Suffix {
    fn as_ref(&self) -> &[u8] {
        self.view().as_slice()
    }
}

impl AsMut<[u8]> for Suffix {
    fn as_mut(&mut self) -> &mut [u8] {
        let len = self.storage.len() - self.start;
        unsafe { range_mut(self.storage.as_mut_ptr(), self.start, len) }
    }
}

impl buffer::Residency for Suffix {
    fn resident(&self) -> usize {
        self.storage.capacity()
    }
}

unsafe impl buffer::raw::Source for Suffix {}
unsafe impl buffer::raw::Mutable for Suffix {}

const _: () = {
    assert!(size_of::<Suffix>() == 4 * size_of::<usize>());
    assert!(size_of::<Suffix<&mut write::raw::Grant, 1>>() == 2 * size_of::<usize>());
};
