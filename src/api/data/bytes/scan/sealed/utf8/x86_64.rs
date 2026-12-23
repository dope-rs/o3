use std::arch::x86_64;

const AHEAD: usize = 3;
const WIDTH: usize = 64;
type Window = [u8; AHEAD + WIDTH];

#[inline(never)]
pub(super) fn is_utf8(text: &[u8]) -> bool {
    // SAFETY: this backend is built only where sse2 is there
    unsafe { is_whole(text) }
}

#[target_feature(enable = "sse2")]
fn is_whole(text: &[u8]) -> bool {
    let mut window = [0; AHEAD + WIDTH];
    let Some(first) = text.first_chunk::<WIDTH>() else {
        window[AHEAD..][..text.len()].copy_from_slice(text);
        return is_part(&window);
    };
    window[AHEAD..].copy_from_slice(first);
    if !is_part(&window) {
        return false;
    }
    let mut rest = &text[WIDTH - AHEAD..];
    while let Some(window) = rest.first_chunk() {
        if !is_part(window) {
            return false;
        }
        rest = &rest[WIDTH..];
    }
    window = [0; AHEAD + WIDTH];
    window[..rest.len()].copy_from_slice(rest);
    is_part(&window)
}

#[target_feature(enable = "sse2")]
fn lanes(window: &Window, at: usize) -> x86_64::__m128i {
    use std::arch::x86_64::_mm_set_epi64x;
    let bits = window[at..]
        .first_chunk()
        .map_or(0, |word| u128::from_le_bytes(*word));
    _mm_set_epi64x((bits >> 64) as i64, bits as i64)
}

#[target_feature(enable = "sse2")]
fn is_part(window: &Window) -> bool {
    use std::arch::x86_64::_mm_movemask_epi8;
    let mut all = lanes(window, AHEAD);
    for at in [0, 16, 32, 48] {
        all = x86_64::_mm_or_si128(all, lanes(window, at));
    }
    all = x86_64::_mm_or_si128(all, lanes(window, WIDTH + AHEAD - 16));
    if _mm_movemask_epi8(all) == 0 {
        return true;
    }
    let mut bad = x86_64::_mm_setzero_si128();
    for at in [0, 16, 32, 48] {
        bad = x86_64::_mm_or_si128(bad, faults(window, at));
    }
    _mm_movemask_epi8(x86_64::_mm_cmpeq_epi8(bad, x86_64::_mm_setzero_si128())) == 0xffff
}

#[target_feature(enable = "sse2")]
fn faults(window: &Window, at: usize) -> x86_64::__m128i {
    use std::arch::x86_64::{
        _mm_and_si128, _mm_cmpgt_epi8, _mm_set1_epi8, _mm_subs_epu8, _mm_xor_si128,
    };
    let fill = |byte: u8| _mm_set1_epi8(byte.cast_signed());
    let word = lanes(window, at + AHEAD);
    let lead = lanes(window, at + 2);
    let open = x86_64::_mm_or_si128(
        _mm_subs_epu8(lead, fill(0xbf)),
        x86_64::_mm_or_si128(
            _mm_subs_epu8(lanes(window, at + 1), fill(0xdf)),
            _mm_subs_epu8(lanes(window, at), fill(0xef)),
        ),
    );
    let tail = _mm_cmpgt_epi8(fill(0xc0), word);
    let lost = x86_64::_mm_cmpeq_epi8(
        x86_64::_mm_cmpeq_epi8(open, x86_64::_mm_setzero_si128()),
        tail,
    );
    let third = _mm_and_si128(_mm_cmpgt_epi8(fill(0xa0), word), fill(0xe0 ^ 0xed));
    let third = x86_64::_mm_cmpeq_epi8(_mm_xor_si128(lead, third), fill(0xed));
    let fourth = _mm_and_si128(_mm_cmpgt_epi8(fill(0x90), word), fill(0xf0 ^ 0xf4));
    let fourth = x86_64::_mm_cmpeq_epi8(_mm_xor_si128(lead, fourth), fill(0xf4));
    let wide = x86_64::_mm_cmpeq_epi8(_mm_and_si128(word, fill(0xfe)), fill(0xc0));
    let never = x86_64::_mm_or_si128(wide, _mm_subs_epu8(word, fill(0xf4)));
    x86_64::_mm_or_si128(
        x86_64::_mm_or_si128(lost, never),
        x86_64::_mm_or_si128(third, fourth),
    )
}
