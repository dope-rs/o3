use crate::{
    alloc,
    base::marker::ThreadBound,
    mem::slot::{Occupied, Tagged, Vacant},
};
use std::ops::ControlFlow;

mod selected;

pub(in crate::mem) use selected::Selected;

/// Owns an optional value and its lifecycle metadata.
#[derive(Debug)]
#[repr(C)]
pub struct Storage<T, M = ()> {
    value: Option<T>,
    metadata: M,
    bound: ThreadBound,
}

impl<T, M: Default> Default for Storage<T, M> {
    fn default() -> Self {
        Self::new(M::default())
    }
}

impl<T, M: alloc::Blank> alloc::Blank for Storage<T, M> {
    const BLANK: Self = Self::new(M::BLANK);
}

impl<T, M> Storage<T, M> {
    /// # Safety
    /// This exact cell is initialized and its lifecycle is frozen for the loan.
    pub unsafe fn project(&self) -> &T {
        Selected(&self.value).into_ref()
    }

    /// # Safety
    /// This exact cell is initialized and remains initialized for the returned loan.
    pub unsafe fn project_mut(&mut self) -> &mut T {
        Selected(&mut self.value).into_mut()
    }

    /// # Safety
    /// This exact cell is initialized. End every authority depending on that
    /// initialization before transferring this exclusive take capability.
    pub unsafe fn occupy(&mut self) -> Occupied<'_, T, (), Tagged> {
        Selected(&mut self.value).into()
    }

    /// # Safety
    /// This exact cell is vacant and exclusively borrowed until initialization.
    pub unsafe fn vacancy(&mut self) -> Vacant<'_, T, (), Tagged> {
        Selected(&mut self.value).into()
    }

    pub const fn new(metadata: M) -> Self {
        Self {
            value: None,
            metadata,
            bound: ThreadBound::NEW,
        }
    }

    pub const fn filled(value: T, metadata: M) -> Self {
        Self {
            value: Some(value),
            metadata,
            bound: ThreadBound::NEW,
        }
    }

    pub fn insert(&mut self, value: T) -> Occupied<'_, T, (), Tagged> {
        self.value = Some(value);
        Selected(&mut self.value).into()
    }

    pub fn clear(&mut self) -> Vacant<'_, T, (), Tagged> {
        self.value = None;
        Selected(&mut self.value).into()
    }

    pub const fn metadata(&self) -> &M {
        &self.metadata
    }

    pub fn metadata_mut(&mut self) -> &mut M {
        &mut self.metadata
    }

    pub const fn get(&self) -> Option<&T> {
        self.value.as_ref()
    }

    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }

    pub fn occupied(&mut self) -> Option<Occupied<'_, T, (), Tagged>> {
        self.entry().break_value()
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, T, (), Tagged>> {
        self.entry().continue_value()
    }

    pub fn entry(&mut self) -> ControlFlow<Occupied<'_, T, (), Tagged>, Vacant<'_, T, (), Tagged>> {
        Storage::select(&mut self.value)
    }
}

impl<T> Storage<T> {
    pub fn select(
        value: &mut Option<T>,
    ) -> ControlFlow<Occupied<'_, T, (), Tagged>, Vacant<'_, T, (), Tagged>> {
        if value.is_some() {
            ControlFlow::Break(Selected(value).into())
        } else {
            ControlFlow::Continue(Selected(value).into())
        }
    }
}
