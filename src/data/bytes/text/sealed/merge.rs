use crate::data::bytes::text::row;

/// the rows of `left`, whose places at the front are free now, among those behind them, all in order
pub(in crate::data::bytes::text) fn merge<'a, V: Copy + Ord>(
    rows: &mut [row::Row<'a, V>],
    left: &[row::Row<'a, V>],
) {
    if left.is_empty() || left.len() >= rows.len() {
        return;
    }
    let (mine, all) = (left.as_ptr_range(), rows.as_mut_ptr_range());
    // SAFETY: `to` stays behind `two` by the rows of `left` that are not laid down yet, and none goes past its end
    unsafe {
        let (mut one, mut two, mut to) = (mine.start, all.start.add(left.len()), all.start);
        loop {
            if (*two).is_before(&*one) {
                to.copy_from_nonoverlapping(two, 1);
                two = two.add(1);
                to = to.add(1);
                if two == all.end {
                    return to.copy_from_nonoverlapping(one, mine.end.offset_from_unsigned(one));
                }
            } else {
                to.copy_from_nonoverlapping(one, 1);
                one = one.add(1);
                to = to.add(1);
                if one == mine.end {
                    return;
                }
            }
        }
    }
}
