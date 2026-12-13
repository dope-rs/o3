use crate::depot::{self, heap};

pub(in crate::depot) unsafe fn sink<'a, S: heap::raw::Source + ?Sized, C: depot::raw::Count>(
    source: &'a S,
    mut spot: u32,
    rank: S::Rank<'a>,
) -> u32 {
    let len = source.len();
    let direct = C::MAX <= 1u32 << 31;
    while direct || spot < len / 2 {
        let mut child = spot * 2 + 1;
        if direct && child >= len {
            break;
        }
        let next = child + 1;
        let mut best = unsafe { source.rank(child) };
        if next < len {
            let right = unsafe { source.rank(next) };
            if right < best {
                child = next;
                best = right;
            }
        }
        if rank <= best {
            break;
        }
        unsafe { source.shift(child, spot) };
        spot = child;
    }
    spot
}
