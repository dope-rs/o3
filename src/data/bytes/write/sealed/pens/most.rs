use crate::{
    data::bytes::write::{self, swap},
    proof::{decimal, width},
};
use std::convert;

/// what a phrase may touch at most, and whether it writes all of that
pub(in crate::data::bytes::write::sealed) struct Most {
    more: usize,
    fixed: usize,
    slack: usize,
    pub(in crate::data::bytes::write::sealed) is_exact: bool,
}

impl Most {
    const BLANK: Self = Self {
        more: 0,
        fixed: 0,
        slack: 0,
        is_exact: true,
    };

    pub(in crate::data::bytes::write::sealed) fn of(source: &impl write::Phrase) -> Self {
        let mut most = Self::BLANK;
        let Ok(()) = source.stream(&mut most);
        most
    }

    pub(in crate::data::bytes::write::sealed) const fn sum(&self) -> usize {
        let fixed = self.fixed.saturating_add(self.slack);
        self.more.saturating_add(fixed)
    }

    fn grows(
        &mut self,
        more: usize,
        fixed: usize,
        slack: usize,
    ) -> Result<(), convert::Infallible> {
        self.more = self.more.saturating_add(more);
        self.fixed = self.fixed.saturating_add(fixed);
        self.slack = self.slack.max(slack);
        self.is_exact = false;
        Ok(())
    }
}

impl write::Stream for Most {
    type Error = convert::Infallible;

    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.more = self.more.saturating_add(source.len());
        Ok(())
    }

    fn number<T: width::Bitwidth>(&mut self, _: &decimal::Printer<T>) -> Result<(), Self::Error> {
        use crate::data::bytes::write::sealed::digits::slack;
        let limit = decimal::Printer::<T>::LIMIT;
        self.grows(0, limit, slack(limit))
    }

    fn prefix(&mut self, text: write::Prefix<'_>) -> Result<(), Self::Error> {
        self.grows(text.parts().1, 0, 16)
    }

    fn block<const N: usize>(&mut self, _: write::Block<'_, N>) -> Result<(), Self::Error> {
        self.grows(0, N, 0)
    }

    fn fixed<const N: usize>(&mut self, text: &'static write::Fixed<N>) -> Result<(), Self::Error> {
        self.grows(0, text.len(), 15)
    }

    fn lead<const N: usize>(&mut self, lead: &'static write::Lead<N>) -> Result<(), Self::Error> {
        self.grows(0, lead.text.len(), 16)
    }

    fn swap<const SET: u128>(&mut self, text: swap::Spelled<'_, SET>) -> Result<(), Self::Error> {
        self.grows(text.0.len(), 0, 0)
    }

    fn unread<const SET: u128>(
        &mut self,
        lent: write::Unread<'_>,
        _: &swap::Table<SET>,
    ) -> Result<(), Self::Error> {
        self.grows(lent.text.bytes().len(), 0, 16)
    }

    fn real(&mut self, _: decimal::Real) -> Result<(), Self::Error> {
        use crate::data::bytes::write::sealed::digits::REAL;
        self.grows(0, REAL, 0)
    }

    fn flag(&mut self, _: bool) -> Result<(), Self::Error> {
        self.grows(0, LONG, 4)
    }
}

const LONG: usize = write::FLAGS[0].len();
