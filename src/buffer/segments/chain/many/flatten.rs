use std::{num::NonZero, ops::ControlFlow, ptr};

use crate::{
    buffer::{
        self,
        segments::{Nonempty, Shape, assembly},
        storage,
    },
    mem::Rejected,
};

enum State<T: buffer::raw::Segment> {
    Input(Shape<T>),
    Copying {
        source: Nonempty<T>,
        offset: usize,
        output: storage::Owned,
    },
}

pub struct Flatten<T: buffer::raw::Segment> {
    state: State<T>,
}

#[derive(Debug)]
pub enum Error {
    Assembly(assembly::Error),
    Finished,
}

impl<T: buffer::raw::Segment> Flatten<T> {
    pub const fn new(source: Shape<T>) -> Self {
        Self {
            state: State::Input(source),
        }
    }

    pub fn try_extend(&mut self, source: Shape<T>) -> Result<(), Rejected<Shape<T>, Error>> {
        match &mut self.state {
            State::Input(target) => match target.try_append(source) {
                Ok(()) => Ok(()),
                Err(rejected) => {
                    let (source, error) = rejected.into_parts();
                    Err(Rejected::new(source, Error::Assembly(error)))
                }
            },
            State::Copying { .. } => Err(Rejected::new(source, Error::Finished)),
        }
    }

    pub fn try_step(
        &mut self,
        mut budget: NonZero<usize>,
    ) -> Result<ControlFlow<T, ()>, storage::AllocError>
    where
        T: Default + From<storage::Shared>,
    {
        let state = ptr::addr_of_mut!(self.state);
        loop {
            match &mut self.state {
                State::Input(Shape::Empty) => return Ok(ControlFlow::Break(T::default())),
                State::Input(Shape::One(owner)) => {
                    // Exclusive input is replaced before its only owner can escape.
                    let owner = unsafe { ptr::read(owner) };
                    unsafe { ptr::write(state, State::Input(Shape::Empty)) };
                    return Ok(ControlFlow::Break(owner.into_storage()));
                }
                State::Input(Shape::Many(source)) => {
                    let output = storage::Owned::try_with(source.len().get())?;
                    // Allocation succeeded; only infallible field transfer follows.
                    let source = unsafe { ptr::read(source) };
                    unsafe {
                        ptr::write(
                            state,
                            State::Copying {
                                source: Nonempty::Many(source),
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
                } => loop {
                    let bytes = source.front().as_ref();
                    let remaining = bytes.len() - *offset;
                    let amount = budget.get().min(remaining);
                    let prefix = output.len() as u32;
                    // Admitted total bounds the disjoint output; offset is strictly
                    // inside this nonempty owner and budget is nonzero.
                    unsafe {
                        let bytes = bytes.get_unchecked(*offset..*offset + amount);
                        buffer::raw::Slices::new(NonZero::new_unchecked(amount as u32), [bytes])
                            .replace(output, prefix);
                    }
                    let left = budget.get() - amount;
                    if amount < remaining {
                        *offset += amount;
                        return Ok(ControlFlow::Continue(()));
                    }
                    match source {
                        Nonempty::One(_) => {
                            // End the old owner before any conversion can observe self.
                            let source = unsafe { ptr::read(source) };
                            let output = unsafe { ptr::read(output) };
                            unsafe {
                                ptr::write(state, State::Input(Shape::Empty));
                            }
                            let output = output.freeze();
                            drop(source);
                            return Ok(ControlFlow::Break(T::from(output)));
                        }
                        Nonempty::Many(many) => {
                            let (head, last) = many.edit().unlink::<true>();
                            drop(head);
                            if let Some(last) = last {
                                *source = Nonempty::One(last);
                            }
                        }
                    }
                    *offset = 0;
                    let Some(left) = NonZero::new(left) else {
                        return Ok(ControlFlow::Continue(()));
                    };
                    budget = left;
                },
            }
        }
    }
}
