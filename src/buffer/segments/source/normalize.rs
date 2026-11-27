use std::{num::NonZero, ops::ControlFlow, ptr};

use crate::buffer::{raw::Exclusive as _, resident, segments::Count, storage};

use super::{Source, State as Input};

enum State<'d> {
    Input(Source<'d>),
    Copying {
        source: Source<'d>,
        offset: usize,
        output: storage::Owned,
    },
}

pub struct Normalize<'d> {
    state: State<'d>,
}

impl<'d> Source<'d> {
    pub fn normalize(self) -> Normalize<'d> {
        Normalize {
            state: State::Input(self),
        }
    }
}

impl<'d> Normalize<'d> {
    /// Returns retained input, including the whole partially copied front span.
    pub fn into_source(self) -> Source<'d> {
        match self.state {
            State::Input(source) | State::Copying { source, .. } => source,
        }
    }

    pub fn try_step<const RETAIN: bool>(
        &mut self,
        budget: NonZero<usize>,
        original_parts: &Count,
    ) -> Result<ControlFlow<resident::Shared<'d>, ()>, storage::AllocError> {
        let state = ptr::addr_of_mut!(self.state);
        loop {
            match &mut self.state {
                State::Input(source) => {
                    let input = ptr::addr_of_mut!(source.state);
                    let len = match &mut source.state {
                        Input::Empty => return Ok(ControlFlow::Break(resident::Shared::default())),
                        Input::Contiguous(owner) => {
                            let len = owner.len().get();
                            if RETAIN || *original_parts == Count::ONE
                                || len == crate::buffer::Residency::resident(owner)
                            {
                                // SAFETY: exclusive input transfers its only stored owner,
                                // then replaces that storage before the owner escapes.
                                let owner = unsafe { ptr::read(owner) };
                                unsafe {
                                    ptr::write(state, State::Input(Source { state: Input::Empty }));
                                }
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            len
                        }
                        Input::Node(chain) => {
                            // SAFETY: input is the state exclusively owning this Node.
                            if let Some(owner) = unsafe { chain.take_contiguous(input) } {
                                return Ok(ControlFlow::Break(owner));
                            }
                            chain.totals().len
                        }
                        Input::Prepared(prepared) => {
                            // SAFETY: input exclusively owns this admitted nonempty partition.
                            match unsafe { prepared.take_contiguous(input) } {
                                ControlFlow::Break(owner) => return Ok(ControlFlow::Break(owner)),
                                ControlFlow::Continue(len) => len,
                            }
                        }
                        Input::Ranges(owner) => owner.len(),
                        Input::Mixed(chain) => chain.totals().len,
                    };
                    let output = storage::Owned::try_with(len)?;
                    // SAFETY: allocation succeeded; the following transition
                    // moves this source once and calls no fallible operation.
                    let source = unsafe { ptr::read(source) };
                    unsafe {
                        ptr::write(
                            state,
                            State::Copying {
                                source,
                                offset: 0,
                                output,
                            },
                        );
                    }
                }
                State::Copying {
                    source,
                    offset,
                    output,
                } => {
                    let mut left = budget.get();
                    while let Some(bytes) = source.front() {
                        let len = bytes.len();
                        let remaining = len - *offset;
                        let amount = left.min(remaining);
                        let (written, spare) = output.spare_parts();
                        let complete = amount == spare.len();
                        // SAFETY: the initial allocation covers the complete source.
                        // Offset stays inside this nonempty front; copied bytes plus
                        // the remaining source fit that same disjoint output extent.
                        unsafe {
                            ptr::copy_nonoverlapping(
                                bytes.as_ptr().add(*offset),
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
                        // SAFETY: this unchanged front has been copied completely;
                        // no charge is accumulated into an external destination.
                        unsafe { super::raw::pop_front::<false, 0>(source, len, []) };
                        *offset = 0;
                        left -= amount;
                        if left == 0 {
                            return Ok(ControlFlow::Continue(()));
                        }
                    }
                    // SAFETY: this transition consumes both initialized fields once
                    // and clears their storage before either owner is finalized.
                    let source = unsafe { ptr::read(source) };
                    let output = unsafe { ptr::read(output) };
                    unsafe {
                        ptr::write(state, State::Input(Source { state: Input::Empty }));
                    }
                    let output = output.freeze();
                    drop(source);
                    return Ok(ControlFlow::Break(output.into()));
                }
            }
        }
    }
}
