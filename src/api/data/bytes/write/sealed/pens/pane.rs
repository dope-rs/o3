use crate::{
    data::bytes::write::{self, sealed::pens::ink, swap},
    proof::outcome,
};
use std::mem;

/// a room that does not grow, for one phrase
pub(in crate::data::bytes::write::sealed) struct Pane<'a>(&'a mut [mem::MaybeUninit<u8>]);

impl<'a> From<&'a mut [mem::MaybeUninit<u8>]> for Pane<'a> {
    #[inline(always)]
    fn from(room: &'a mut [mem::MaybeUninit<u8>]) -> Self {
        Self(room)
    }
}

impl<'a> From<&'a mut [u8]> for Pane<'a> {
    #[inline(always)]
    fn from(bytes: &'a mut [u8]) -> Self {
        use std::ptr::from_mut;
        let room = from_mut(bytes) as *mut [mem::MaybeUninit<u8>];
        // SAFETY: only bytes are written into a pane, so bytes are what it leaves behind
        Self(unsafe { &mut *room })
    }
}

impl Pane<'_> {
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) fn write(
        mut self,
        source: &impl write::Phrase,
    ) -> Result<ink::Wrote, outcome::Dearth<usize, usize>> {
        use crate::data::bytes::write::sealed::pens::ink::Ink;
        Ink::write(source, &mut self)
    }

    /// piece by piece, each asked for
    pub(in crate::data::bytes::write::sealed) fn exact(
        mut self,
        source: &impl write::Phrase,
    ) -> Result<usize, outcome::Dearth<usize, usize>> {
        use crate::data::bytes::write::sealed::pens::count::Count;
        let (need, spare) = (Count::<true>::of(source), self.0.len());
        if need > spare {
            return Err(outcome::Dearth { need, spare });
        }
        source.stream(&mut self)?;
        Ok(need)
    }
}

impl ink::Door for Pane<'_> {
    type Error = outcome::Dearth<usize, usize>;

    #[inline(always)]
    fn spare(&self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn free(&mut self) -> &mut [mem::MaybeUninit<u8>] {
        self.0
    }

    #[inline(always)]
    fn more(&mut self, need: usize) -> Result<usize, Self::Error> {
        let spare = self.0.len();
        Err(outcome::Dearth { need, spare })
    }

    #[inline(always)]
    fn late<const SET: u128>(
        &mut self,
        wrote: ink::Wrote,
        _: swap::Spelled<'_, SET>,
        free: usize,
    ) -> Result<usize, Self::Error> {
        let spare = self.0.len() - wrote.count();
        let need = spare - free + 7;
        Err(outcome::Dearth { need, spare })
    }
}

impl write::Stream for Pane<'_> {
    type Error = outcome::Dearth<usize, usize>;

    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        let (need, spare) = (source.len(), self.0.len());
        let place = self.0.split_off_mut(..need);
        place
            .ok_or(outcome::Dearth { need, spare })?
            .write_copy_of_slice(source);
        Ok(())
    }
}
