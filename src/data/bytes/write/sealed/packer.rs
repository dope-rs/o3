use crate::{data::bytes::write, proof::outcome};

/// packs bits, the lowest first, behind the text of a [`write::Spill`]
///
/// ```
/// let mut window = [0; 32];
/// let mut text = o3::data::bytes::write::Spill::new(&mut window);
/// text.run("bits: ");
/// let mut bits = text.bits(4);
/// bits.put(0b101, 3);
/// bits.put(0b1_1111_1000, 9);
/// assert_eq!(bits.finish(), Ok(()));
/// assert_eq!(text.live(), b"bits: \xc5\x0f");
/// ```
#[must_use]
pub struct Packer<'s, 'a> {
    text: &'s mut write::Spill<'a>,
    at: *mut u8,
    mask: usize,
    end: usize,
    run: u64,
    width: u32,
}

impl<'s, 'a> Packer<'s, 'a> {
    pub(super) fn new(text: &'s mut write::Spill<'a>, most: usize) -> Self {
        let mask = usize::MAX.unbounded_shr(most.leading_zeros());
        let at = text
            .room(mask.saturating_add(size_of::<u64>()))
            .as_mut_ptr();
        Self {
            text,
            at,
            mask,
            end: 0,
            run: 0,
            width: 0,
        }
    }

    /// at most 56 bits between two flushes
    #[inline(always)]
    pub const fn put(&mut self, code: u64, width: u32) {
        self.run |= code << self.width;
        self.width += width;
    }

    #[inline(always)]
    pub fn flush(&mut self) {
        // SAFETY: `new` found `mask` and eight bytes behind `at` that no other reference reaches
        unsafe {
            let place = self.at.add(self.end & self.mask);
            place.cast::<[u8; 8]>().write(self.run.to_le_bytes());
        }
        self.end += (self.width >> 3) as usize;
        self.run >>= self.width & 56;
        self.width &= 7;
    }

    pub fn finish(mut self) -> Result<(), outcome::Dearth<usize, usize>> {
        self.flush();
        let need = self.end + usize::from(self.width != 0);
        if need > self.mask {
            let spare = self.mask;
            return Err(outcome::Dearth { need, spare });
        }
        self.at = self.at.wrapping_add(need);
        Ok(())
    }
}

impl Drop for Packer<'_, '_> {
    /// what lies behind `at` is no text
    fn drop(&mut self) {
        let start = self.text.live().as_ptr().addr();
        self.text.truncate(self.at.addr() - start);
    }
}

const _: () = assert!(size_of::<Packer<'_, '_>>() == 48);
