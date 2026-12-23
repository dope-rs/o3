use crate::data::bytes::text::{self, row};

const LEAST: usize = 16;
const NEAR: usize = 128;

/// texts with something beside each, walked in their order whatever the order they came in
///
/// ```
/// let mut towns = o3::data::bytes::text::Sorted::with_capacity(2);
/// towns.push("oslo", 1);
/// towns.push("bergen", 2);
/// assert!(towns.into_iter().eq([("bergen", 2), ("oslo", 1)]));
/// ```
pub struct Sorted<'a, V>(Vec<row::Row<'a, V>>);

impl<'a, V: Copy + Ord> Sorted<'a, V> {
    pub fn with_capacity(count: usize) -> Self {
        Self(Vec::with_capacity(count))
    }

    pub fn push(&mut self, text: &'a str, value: V) {
        self.0.push(row::Row::new(text, value));
    }
}

impl<'a, V: Copy + Ord> IntoIterator for Sorted<'a, V> {
    type Item = (&'a str, V);
    type IntoIter = text::Walk<'a, V>;

    fn into_iter(mut self) -> text::Walk<'a, V> {
        grow(&mut self.0, usize::MAX);
        text::Walk(self.0.into_iter())
    }
}

/// puts the front in order, `least` rows of it or all of them, and says how many
fn grow<V: Copy + Ord>(rows: &mut [row::Row<'_, V>], least: usize) -> usize {
    let mut count = run(rows);
    if count < LEAST {
        let end = LEAST.min(rows.len());
        for at in count..end {
            insert(&mut rows[..=at]);
        }
        count = end;
    }
    while count < least && count < rows.len() {
        let next = count + grow(&mut rows[count..], count / 2);
        join(&mut rows[..next], count);
        count = next;
    }
    count
}

/// how many rows at the front lie in order already
fn run<V: Copy + Ord>(rows: &[row::Row<'_, V>]) -> usize {
    match rows
        .array_windows()
        .position(|[one, two]| two.is_before(one))
    {
        Some(at) => at + 1,
        None => rows.len(),
    }
}

/// brings the last row to its place among those before it
fn insert<V: Copy + Ord>(rows: &mut [row::Row<'_, V>]) {
    let Some((last, rest)) = rows.split_last_mut() else {
        return;
    };
    let row = *last;
    let mut gap = last;
    for place in rest.iter_mut().rev() {
        if !row.is_before(place) {
            break;
        }
        *gap = *place;
        gap = place;
    }
    *gap = row;
}

/// joins the rows before `half` with those behind it, both in order
fn join<V: Copy + Ord>(rows: &mut [row::Row<'_, V>], half: usize) {
    use crate::{data::bytes::text::sealed::merge::merge, proof::Primal as _};
    use std::mem::MaybeUninit;
    let mut near = <[MaybeUninit<_>; NEAR]>::BLANK;
    let left = &rows[..half];
    match near.get_mut(..half) {
        Some(room) => {
            let left = room.write_copy_of_slice(left);
            merge(rows, left);
        }
        None => {
            let left = left.to_vec();
            merge(rows, &left);
        }
    }
}
