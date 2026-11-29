use std::{num::NonZero, ops::ControlFlow, ptr};

use crate::{
    buffer::{
        raw::Exclusive as _,
        resident,
        segments::{Count, key::Occupied},
        storage,
    },
    depot::arena::linked::slots,
};

use super::{Data, State as Input};

pub enum Progress {
    Input,
    Copying {
        offset: usize,
        output: storage::Owned,
    },
}

pub struct Normalize<'d, R: Copy = ()> {
    source: Option<Data<'d, (), R>>,
    progress: Progress,
}

impl<'d, R: Copy> Normalize<'d, R> {
    pub fn new<I: Copy>(source: Option<Data<'d, I, R>>) -> Self {
        Self {
            source: source.map(Data::into_inline),
            progress: Progress::Input,
        }
    }

    /// Returns input, including the whole partially copied front span.
    pub fn into_source(self) -> Option<Data<'d, (), R>> {
        self.source
    }

    pub fn try_step<const RETAIN: bool>(
        &mut self,
        budget: NonZero<usize>,
        original_parts: &Count,
    ) -> Result<ControlFlow<resident::Shared<'d>, ()>, storage::AllocError> {
        // SAFETY: these private fields remain one unchanged normalization.
        unsafe { try_step::<RETAIN>(&mut self.source, &mut self.progress, budget, original_parts) }
    }
}

/// # Safety
/// progress is Input or the continuation issued for this same source by this
/// function. Neither value was changed independently during Copying.
pub unsafe fn try_step<'d, const RETAIN: bool>(
    source: &mut Option<Data<'d, (), impl Copy>>,
    progress: &mut Progress,
    budget: NonZero<usize>,
    original_parts: &Count,
) -> Result<ControlFlow<resident::Shared<'d>, ()>, storage::AllocError> {
    loop {
        match &mut *progress {
            Progress::Input => {
                let input = ptr::from_mut(source);
                let Some(value) = source.as_mut() else {
                    return Ok(ControlFlow::Break(resident::Shared::default()));
                };
                let len = match &mut value.state {
                    Input::Contiguous { owner, .. } => {
                        let len = owner.len().get();
                        if RETAIN
                            || *original_parts == Count::ONE
                            || len == crate::buffer::Residency::resident(owner)
                        {
                            let owner = unsafe { ptr::read(owner) };
                            unsafe { ptr::write(input, None) };
                            return Ok(ControlFlow::Break(owner.into_storage()));
                        }
                        len
                    }
                    Input::Ranges { owner, .. } => owner.len(),
                    Input::Plain { root, key } => match unsafe { key.occupied() } {
                        Occupied::Single(index) => {
                            let owner = unsafe { root.get().nodes.take::<_, true>(index) };
                            let original = unsafe { ptr::read(root) };
                            unsafe { ptr::write(input, None) };
                            drop(original);
                            return Ok(ControlFlow::Break(owner.into_storage()));
                        }
                        Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                            .totals
                            .len
                            .get(),
                    },
                    Input::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                        Occupied::Single(index) => {
                            let metadata = unsafe { &*ptr::from_ref(root.get()) };
                            match unsafe { &mut *metadata.nodes.value_ptr(index) } {
                                super::Part::Contiguous(owner) => {
                                    let owner = unsafe { ptr::read(owner) };
                                    let original = unsafe { ptr::read(root) };
                                    unsafe {
                                        ptr::write(input, None);
                                        metadata.nodes.set_next(index, index);
                                    }
                                    drop(unsafe {
                                        slots::Vacant::detached(&metadata.nodes, index)
                                    });
                                    drop(original);
                                    return Ok(ControlFlow::Break(owner.into_storage()));
                                }
                                super::Part::Ranges(owner, _) => owner.len(),
                            }
                        }
                        Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                            .totals
                            .len
                            .get(),
                    },
                };
                let output = storage::Owned::try_with(len)?;
                *progress = Progress::Copying { offset: 0, output };
            }
            Progress::Copying { offset, output } => {
                let mut left = budget.get();
                while let Some(value) = source.as_ref() {
                    let bytes = value.front();
                    let len = bytes.len().get();
                    let remaining = len - *offset;
                    let amount = left.min(remaining);
                    let (written, spare) = output.spare_parts();
                    let complete = amount == spare.len();
                    unsafe {
                        ptr::copy_nonoverlapping(
                            bytes.as_ref().as_ptr().add(*offset),
                            spare.as_mut_ptr().cast::<u8>(),
                            amount,
                        );
                    }
                    *written += amount as u32;
                    if complete {
                        break;
                    }
                    if amount < remaining {
                        *offset += amount;
                        return Ok(ControlFlow::Continue(()));
                    }
                    unsafe { super::pop_front::<0>(source, len, []) };
                    *offset = 0;
                    left -= amount;
                    if left == 0 {
                        return Ok(ControlFlow::Continue(()));
                    }
                }
                let output = unsafe { ptr::read(output) };
                unsafe { ptr::write(progress, Progress::Input) };
                let output = output.freeze();
                drop(source.take());
                return Ok(ControlFlow::Break(output.into()));
            }
        }
    }
}
