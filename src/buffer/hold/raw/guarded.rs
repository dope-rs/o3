use crate::{
    buffer::{
        self, Residency, View,
        hold::{self, Owner, limits},
        resident::Budget,
        storage::{Owned, Shared},
        write::consume::scope::{self, Prefix},
    },
    mem::slot,
};

pub struct Guarded<S, G> {
    source: S,
    _guard: G,
}

impl<S, G> Guarded<S, G> {
    pub fn new(source: S, guard: G) -> Self {
        Self {
            source,
            _guard: guard,
        }
    }

    fn project(view: View<'_, Self>) -> View<'_, S> {
        View {
            source: &view.source.source,
            proof: view.proof,
        }
    }
}

impl<S: AsRef<[u8]>, G> AsRef<[u8]> for Guarded<S, G> {
    fn as_ref(&self) -> &[u8] {
        self.source.as_ref()
    }
}

impl<S: Residency, G> Residency for Guarded<S, G> {
    fn resident(&self) -> usize {
        self.source.resident()
    }
}

unsafe impl<S: hold::raw::Cursor, G> hold::raw::Cursor for Guarded<S, G> {
    fn select(&mut self) -> Result<Option<hold::raw::Selected<'_, Self>>, scope::Error> {
        let Some(head) = self.source.select()? else {
            return Ok(None);
        };
        let len = head.len;
        Ok(Some(hold::raw::Selected { source: self, len }))
    }
}

unsafe impl<S: buffer::raw::Consume, G> buffer::raw::Consume for Guarded<S, G> {
    fn consume<const LIMIT: u32>(prefix: buffer::raw::Input<&mut Self, Prefix<LIMIT>>) {
        let (this, end) = prefix.into_parts();
        S::consume(unsafe { buffer::raw::Input::from_parts(&mut this.source, end) });
    }
}

unsafe impl<'d, S: hold::raw::Retain<'d>, G> hold::raw::Retain<'d> for Guarded<S, G> {
    type Payer = S::Payer;

    fn try_copy<'p, T: From<Owned<Budget<'d>>>, B>(
        view: View<'_, Self>,
        budget: Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        S::try_copy(Self::project(view), budget, out)
    }

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<Budget<'d>>>, B>(
        view: View<'_, Self>,
        budget: Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        S::try_retain(Self::project(view), budget, out)
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        view: View<'_, Self>,
        budget: Budget<'d, Self::Payer>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> hold::raw::Probe<'p, T, B> {
        S::try_share(Self::project(view), budget, limit, out)
    }
}
