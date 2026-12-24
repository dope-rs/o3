use crate::{
    data::bytes::text,
    proof::{self, outcome},
};

/// how the texts miss the `N` of a [`text::Joined`]
#[derive(Debug, Eq, PartialEq)]
pub enum Size {
    Overflow(outcome::Overload<usize, usize>),
    Mismatch(outcome::Unequal<usize, usize>),
}

/// texts laid one behind the other in `N` bytes, for a constant
pub struct Joined<const N: usize> {
    value: [u8; N],
    used: usize,
}

impl<const N: usize> proof::Primal for Joined<N> {
    const BLANK: Self = Self {
        value: [0; N],
        used: 0,
    };
}

impl<const N: usize> Joined<N> {
    pub const fn push(&mut self, mut fields: &[&str]) -> Result<(), Size> {
        while let [field, rest @ ..] = fields {
            let Some(next) = self.used.checked_add(field.len()) else {
                return Err(Size::Overflow(outcome::Overload {
                    left: self.used,
                    right: field.len(),
                }));
            };
            if next <= N {
                let (prefix, _) = self.value.split_at_mut(next);
                let (_, out) = prefix.split_at_mut(self.used);
                out.copy_from_slice(field.as_bytes());
            }
            self.used = next;
            fields = rest;
        }
        Ok(())
    }

    pub const fn finish(self) -> Result<text::Str<[u8; N]>, Size> {
        if self.used == N {
            // SAFETY: whole texts, one behind the other, fill the array
            Ok(unsafe { text::Str::joined(self.value) })
        } else {
            Err(Size::Mismatch(outcome::Unequal {
                target: N,
                source: self.used,
            }))
        }
    }
}
