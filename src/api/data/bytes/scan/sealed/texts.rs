const HIGH: u128 = u128::from_le_bytes([128; 16]);

#[inline(always)]
pub(in crate::data::bytes::scan) fn plain(text: &[u8]) -> &[u8] {
    use crate::data::bytes::scan::sealed::backend::is_plain;
    if let Some(last) = text.last_chunk::<64>() {
        let mut rest = text;
        while let Some((block, tail)) = rest.split_first_chunk::<64>() {
            if !is_plain(block.as_chunks().0.iter()) {
                return rest;
            }
            rest = tail;
        }
        return if is_plain(last.as_chunks().0.iter()) {
            &[]
        } else {
            rest
        };
    }
    let is_plain =
        if let (Some(head), Some(last)) = (text.first_chunk::<32>(), text.last_chunk::<32>()) {
            is_plain(head.as_chunks().0.iter().chain(last.as_chunks().0))
        } else if let (Some(head), Some(last)) = (text.first_chunk(), text.last_chunk()) {
            is_plain([head, last].into_iter())
        } else {
            use crate::proof::range::Slice;
            Slice::<16>::prefix(text).word(0) & HIGH == 0
        };
    if is_plain { &[] } else { text }
}
