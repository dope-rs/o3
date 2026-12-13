use std::{marker, num::NonZero, ptr::NonNull};

use crate::{
    alloc::Global,
    buffer::{
        self,
        bytes::window::Capacity,
        pool::{self, owners, state},
        resident::{
            self, AllocError,
            staging::{Header, Layout, Mode, Plan},
        },
    },
    mem::{self, credit, rc},
};

/// One retained edge to the staging allocation authority.
#[repr(transparent)]
pub struct Pool<'d, P> {
    inner: mem::raw::Owner<Header<'d>>,
    payer: marker::PhantomData<P>,
}

impl<'d, P: resident::Payer> Pool<'d, P> {
    pub fn try_new(budget: resident::Budget<'d>, layout: Layout) -> Result<Self, AllocError> {
        Self::build(budget, layout, Mode::Local)
    }

    pub fn try_account(budget: resident::Budget<'d>, layout: Layout) -> Result<Self, AllocError> {
        Self::build(budget, layout, Mode::Accounted)
    }

    fn build(budget: resident::Budget<'d>, layout: Layout, mode: Mode) -> Result<Self, AllocError> {
        let required = layout.resident();
        if budget.capacity() < required.get() {
            return Err(AllocError::Budget(credit::Error::new(
                required,
                buffer::raw::Policy::available(budget),
            )));
        }
        let warm = pool::Pool::try_account(layout.into(), budget)?;
        let header = Global
            .try_box(Header {
                refs: mem::raw::Count::one(),
                budget,
                warm,
                plan: layout.plan(),
                mode,
            })
            .map_err(AllocError::Exhausted)?;
        // SAFETY: this freshly initialized Header transfers its initial counted edge and its box.
        let inner = unsafe { mem::raw::Owner::from_raw(NonNull::from(Box::leak(header))) };
        Ok(Self {
            inner,
            payer: marker::PhantomData,
        })
    }
}

impl<'d, P> Pool<'d, P> {
    pub(in crate::buffer) fn budget(&self) -> resident::Budget<'d> {
        self.inner.budget
    }

    pub(super) fn warm(&self) -> &pool::Pool<state::Uninit, owners::Resident<'d>> {
        &self.inner.warm
    }

    pub(super) fn plan(&self) -> Plan {
        self.inner.plan
    }

    pub(in crate::buffer) fn growth<const GROW: bool>(
        &self,
        target: NonZero<u32>,
        current: u32,
    ) -> NonZero<u32> {
        if !GROW {
            return target;
        }
        let plan = self.plan();
        let current = NonZero::new(current.max(plan.warm().get())).unwrap_or(plan.warm());
        Capacity::from(current)
            .grow_to(target.into(), plan.ceiling().into())
            .nonzero()
    }

    pub(super) fn mode(&self) -> Mode {
        self.inner.mode
    }
}

impl<P> Pool<'_, P> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            inner: self.inner.try_clone()?,
            payer: marker::PhantomData,
        })
    }
}

const _: () = assert!(size_of::<Pool<'_, ()>>() == size_of::<usize>());
