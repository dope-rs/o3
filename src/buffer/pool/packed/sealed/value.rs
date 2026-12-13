use crate::{
    alloc,
    buffer::{
        pool::packed::{LEN, component, header},
        write::{self, Sink, consume},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grow {
    Reserve(alloc::Error),
    Write(consume::Error),
    ComponentTooLarge { len: usize },
    ValueLengthMismatch { expected: usize, actual: usize },
}

impl From<usize> for Grow {
    fn from(len: usize) -> Self {
        Self::ComponentTooLarge { len }
    }
}

pub struct Value<'a> {
    stage: write::Staged<'a, usize>,
    expected: usize,
}

impl<'a> Value<'a> {
    pub(super) fn try_new(
        bytes: &'a mut Vec<u8>,
        name: &[u8],
        expected: usize,
        flag: bool,
    ) -> Result<Self, Grow> {
        let prefix = header(component(name.len())?, component(expected)?, flag);
        let added = LEN + name.len() + expected;
        let mut stage = write::Staged::try_reserve(bytes, added).map_err(Grow::Reserve)?;
        stage.write_slices([&prefix, name]).map_err(Grow::Write)?;
        Ok(Self { stage, expected })
    }

    pub fn commit(self) -> Result<(), Grow> {
        let missing = self.stage.capacity() - self.stage.len();
        if missing != 0 {
            return Err(Grow::ValueLengthMismatch {
                expected: self.expected,
                actual: self.expected - missing,
            });
        }
        self.stage.commit();
        Ok(())
    }
}

impl write::Destination for Value<'_> {
    fn writer(&mut self) -> &mut impl write::raw::Writer {
        &mut self.stage
    }
}
