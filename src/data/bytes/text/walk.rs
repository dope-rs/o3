use crate::data::bytes::text::row;

/// the texts of a `Sorted` in their order: its last two runs are joined while they are walked
pub struct Walk<'a, V> {
    rows: Vec<row::Row<'a, V>>,
    near: usize,
    half: usize,
    far: usize,
}

impl<'a, V> Walk<'a, V> {
    /// the rows before `half` lie in order, and those from there on
    pub(super) const fn new(rows: Vec<row::Row<'a, V>>, half: usize) -> Self {
        Self {
            rows,
            near: 0,
            half,
            far: half,
        }
    }
}

impl<'a, V: Copy + Ord> Iterator for Walk<'a, V> {
    type Item = (&'a str, V);

    #[inline]
    fn next(&mut self) -> Option<(&'a str, V)> {
        let near = self.rows[..self.half].get(self.near);
        let row = match (near, self.rows.get(self.far)) {
            (Some(near), Some(far)) if far.is_before(near) => {
                self.far += 1;
                far
            }
            (Some(near), _) => {
                self.near += 1;
                near
            }
            (None, far) => {
                let row = far?;
                self.far += 1;
                row
            }
        };
        Some((row.text, row.value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.half - self.near + self.rows.len() - self.far;
        (left, Some(left))
    }
}
