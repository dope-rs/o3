cfg_select! {
    all(target_arch = "aarch64", target_feature = "neon") => {
        use std::arch::aarch64::*;

        use crate::depot::map::compact;
        pub(super) fn group_masks(bytes: &[u8; 32], tag: u8) -> (u32, u32) {
            fn pack(low: uint8x16_t, high: uint8x16_t) -> u32 {
                // SAFETY: this module requires NEON; each weighted eight-byte sum is <=255.
                unsafe {
                    let weights =
                        vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
                    let pairs = vpaddq_u8(vandq_u8(low, weights), vandq_u8(high, weights));
                    let quads = vpaddq_u8(pairs, pairs);
                    let octets = vpaddq_u8(quads, quads);
                    let low = u16::from_ne_bytes([vgetq_lane_u8::<0>(octets), vgetq_lane_u8::<1>(octets)]);
                    let high = u16::from_ne_bytes([vgetq_lane_u8::<2>(octets), vgetq_lane_u8::<3>(octets)]);
                    u32::from(low) | (u32::from(high) << 16)
                }
            }

            // SAFETY: the array admits both unaligned loads, and this module requires NEON.
            unsafe {
                let low = vld1q_u8(bytes.as_ptr());
                let high = vld1q_u8(bytes.as_ptr().add(16));
                let empty = vdupq_n_u8(compact::EMPTY);
                let tag = vdupq_n_u8(tag);
                (
                    pack(vceqq_u8(low, empty), vceqq_u8(high, empty)),
                    pack(vceqq_u8(low, tag), vceqq_u8(high, tag)),
                )
            }
        }
    }
    all(target_arch = "x86_64", target_feature = "sse2") => {
        use std::arch::x86_64::*;

        use crate::depot::map::compact;
        pub(super) fn group_masks(bytes: &[u8; 32], tag: u8) -> (u32, u32) {
            let mut vacant = 0;
            let mut matched = 0;
            // SAFETY: the exact chunks admit both unaligned loads; this module requires SSE2.
            unsafe {
                let empty = _mm_set1_epi8(compact::EMPTY as i8);
                let tag = _mm_set1_epi8(tag as i8);
                for (index, chunk) in bytes.as_chunks::<16>().0.iter().enumerate() {
                    let group = _mm_loadu_si128(chunk.as_ptr().cast());
                    vacant |= (_mm_movemask_epi8(_mm_cmpeq_epi8(group, empty)) as u32) << (index * 16);
                    matched |= (_mm_movemask_epi8(_mm_cmpeq_epi8(group, tag)) as u32) << (index * 16);
                }
            }
            (vacant, matched)
        }
    }
    _ => {
        use crate::depot::map::compact;
        pub(super) fn group_masks(bytes: &[u8; 32], tag: u8) -> (u32, u32) {
            const ONES: u64 = 0x0101_0101_0101_0101;
            const LOW: u64 = 0x7f7f_7f7f_7f7f_7f7f;
            const HIGH: u64 = 0x8080_8080_8080_8080;

            fn pack(word: u64) -> u32 {
                (word.wrapping_mul(0x0002_0408_1020_4081) >> 56) as u32
            }

            fn equal(word: u64, byte: u8) -> u64 {
                let x = word ^ (u64::from(byte) * ONES);
                !(x & LOW).wrapping_add(LOW) & !x & HIGH
            }

            let mut vacant = 0u32;
            let mut matched = 0u32;
            for (index, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
                let word = u64::from_le_bytes(*chunk);
                vacant |= pack(equal(word, compact::EMPTY)) << (index * 8);
                matched |= pack(equal(word, tag)) << (index * 8);
            }
            (vacant, matched)
        }
    }
}
