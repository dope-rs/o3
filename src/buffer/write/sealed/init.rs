use crate::buffer::{self, write, write::consume};

impl<W: write::raw::Writer> write::Init for W {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let (len, mut out) = self.parts();
        let added = source.len();
        let out = consume::Error::take_mut(&mut out, added)?;
        unsafe { source.initialize(write::Output::from_mut(out)) };
        write::raw::advance(len, added);
        Ok(())
    }
}

impl<W: write::raw::Writer> write::Init<usize> for W {
    fn try_init<I: buffer::raw::Initializer<usize>>(
        &mut self,
        source: I,
    ) -> Result<(), Self::Error> {
        let (len, mut spare) = self.parts();
        let out = consume::Error::take_mut(&mut spare, source.len())?;
        let added = unsafe { source.initialize(write::Output::from_mut(out)) };
        write::raw::advance(len, added);
        Ok(())
    }
}

impl write::Init for Vec<u8> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        let mut stage = write::Staged::try_reserve(self, source.len())?;
        let (len, target) = write::raw::Writer::parts(&mut stage);
        // SAFETY: reservation retains the initializer's exact exclusive suffix.
        unsafe { source.initialize(write::Output::from_mut(target)) };
        *len = target.len();
        stage.commit();
        Ok(())
    }
}

impl write::Init for write::Append<'_> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        self.out.try_init(source)
    }
}
