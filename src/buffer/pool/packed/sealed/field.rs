use crate::buffer::{
    pool::packed::{LEN, header},
    write::{self, consume, edit},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Name(usize),
    Value(usize),
    Layout([usize; 3]),
    Write(consume::Error),
}

pub struct Field<'a>(pub(super) edit::Edit<'a, LEN>);

impl Field<'_> {
    pub fn finish(mut self, name: usize, flag: bool) -> Result<(), Error> {
        let payload = self.0.len() - LEN;
        let value = payload
            .checked_sub(name)
            .ok_or(Error::Layout([0, name, payload]))?;
        *self.0.prefix() = header(name as u32, value as u32, flag);
        self.0.commit();
        Ok(())
    }
}

impl write::Destination for Field<'_> {
    fn writer(&mut self) -> &mut impl write::raw::Writer {
        &mut self.0
    }
}
