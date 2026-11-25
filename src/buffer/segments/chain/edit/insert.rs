use crate::{
    buffer,
    buffer::{
        segments,
        segments::{
            Chain, Front, Handle, Totals,
            chain::edit::{Cause, Promotion, Rejected},
            handles::{self, Occupied},
        },
        storage::NonEmpty,
    },
    depot::{
        arena::linked::{fifo::ends, slots},
        capacity,
    },
};

impl<T: buffer::raw::Segment, H: Handle<T>> Chain<T, H> {
    pub fn try_insert(
        &mut self,
        item: NonEmpty<T>,
    ) -> Result<Front<'_, T, H>, crate::mem::Rejected<NonEmpty<T>, segments::Error>> {
        let prior = self.key.state();
        // SAFETY: the decoded key belongs to this exclusively borrowed chain.
        let growth = match unsafe { self.try_growth_at(prior.as_ref(), &item) } {
            Ok(growth) => growth,
            Err(error) => return Err(crate::mem::Rejected::new(item, error.into())),
        };
        let promotion = if matches!(prior, Some(Occupied::Single(_))) {
            match Promotion::try_reserve(handles::descriptors(&self.handle)) {
                Ok(promotion) => Some(promotion),
                Err(shortage) => {
                    return Err(crate::mem::Rejected::new(
                        item,
                        segments::Error::ChainCapacity(shortage),
                    ));
                }
            }
        } else {
            None
        };
        // SAFETY: insertion owns the admitted node and any required descriptor.
        unsafe {
            let index = slots::Vacant::insert_one(handles::nodes(&self.handle), item).into_index();
            let moved = ends::Exclusive::from_ends(index, index);
            self.key
                .append(&self.handle, prior, promotion, moved, growth);
        };
        Ok(Front { sequence: self })
    }

    /// # Safety
    /// The decoded key belongs to this unchanged chain.
    #[inline(always)]
    pub(in crate::buffer::segments::chain) unsafe fn try_growth_at(
        &self,
        prior: Option<&Occupied>,
        item: &NonEmpty<T>,
    ) -> Result<Totals, Rejected> {
        let (count, len, resident) = unsafe { self.totals_at(prior) };
        let growth = Totals::try_new(count, len, resident, item).map_err(Rejected::Total)?;
        handles::nodes(&self.handle)
            .check(capacity::Count::new(1))
            .map_err(|shortage| Rejected::Capacity(count, growth, Cause::Nodes(shortage)))?;
        Ok(growth)
    }
}
