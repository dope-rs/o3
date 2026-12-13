use std::{convert::Infallible, ptr};

use crate::{
    base::Either,
    buffer::{
        Residency, hold, segments,
        storage::{self, inline},
    },
    mem::slot,
};

pub enum Member<'d> {
    Inline(inline::Bytes),
    Copied(Vec<u8>),
    Owned(Vec<u8>),
    Allocated(storage::Owned),
    Complete(storage::Exact),
    Retained(segments::raw::Data<'d, (), Infallible>),
}

pub struct Released<const N: usize> {
    pub resident: usize,
    pub segments: usize,
    pub proof: [hold::Charge; N],
    pub copied: Option<Vec<u8>>,
}

impl<'d> Member<'d> {
    pub fn release<const N: usize>(source: slot::Occupied<'_, Self>) -> Released<N> {
        const { assert!(N <= 1) };
        let mut item = Released {
            resident: 0,
            segments: 1,
            proof: [hold::Charge::default(); N],
            copied: None,
        };
        let len = match source.detach() {
            Self::Inline(_) => return item,
            Self::Copied(data) => {
                item.resident = data.capacity();
                let len = data.len();
                item.copied = Some(unsafe { ptr::read(data) });
                len
            }
            Self::Owned(data) => {
                item.resident = data.capacity();
                let len = data.len();
                unsafe { ptr::drop_in_place(data) };
                len
            }
            Self::Allocated(data) => {
                item.resident = data.capacity();
                let len = data.len();
                unsafe { ptr::drop_in_place(data) };
                len
            }
            Self::Complete(data) => {
                item.resident = data.resident();
                unsafe { ptr::drop_in_place(data) };
                item.resident
            }
            Self::Retained(data) => {
                let (resident, count, _) = data.measure::<true>();
                item.resident = resident;
                item.segments = count.get() as usize;
                let owner = unsafe { slot::raw::Guard::occupied(data) };
                if let [total] = item.proof.as_mut_slice() {
                    unsafe { segments::raw::Data::release(owner, total) };
                }
                return item;
            }
        };
        item.proof = [hold::Charge::from_commit(len, item.resident, 1); N];
        item
    }

    pub(in crate::buffer::segments::scatter) fn view(
        &self,
    ) -> Either<&segments::raw::Data<'d, (), Infallible>, &[u8]> {
        Either::Right(match self {
            Self::Inline(bytes) => bytes.as_ref(),
            Self::Copied(bytes) | Self::Owned(bytes) => bytes.as_slice(),
            Self::Allocated(bytes) => bytes.as_ref(),
            Self::Complete(bytes) => bytes.as_ref(),
            Self::Retained(data) => return Either::Left(data),
        })
    }
}
