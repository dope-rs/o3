use crate::{
    data::bytes::{owned, text},
    proof,
};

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
    pub const fn push(&mut self, mut fields: &[&str]) -> Result<(), text::Size> {
        while let [field, rest @ ..] = fields {
            let Some(next) = self.used.checked_add(field.len()) else {
                use crate::proof::outcome::Overload;
                return Err(text::Size::Overflow(Overload {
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

    pub const fn finish(self) -> Result<owned::Str<[u8; N]>, text::Size> {
        if self.used == N {
            // SAFETY: whole texts, one behind the other, fill the array
            Ok(unsafe { owned::Str::joined(self.value) })
        } else {
            use crate::proof::outcome::Unequal;
            Err(text::Size::Mismatch(Unequal {
                target: N,
                source: self.used,
            }))
        }
    }
}
