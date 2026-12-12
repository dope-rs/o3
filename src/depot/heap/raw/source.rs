pub trait Source {
    type Rank<'a>: Copy + Ord
    where
        Self: 'a;

    fn len(&self) -> u32;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// `spot` is a member below `len`.
    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_>;

    /// # Safety
    /// `from` is a member below `len` and `to` is the hole.
    unsafe fn shift(&self, from: u32, to: u32);

    /// # Safety
    /// `spot` is the hole, every spot above it on its root path is a member.
    unsafe fn rise<'a>(&'a self, mut spot: u32, rank: Self::Rank<'a>) -> u32 {
        while spot != 0 {
            let parent = (spot - 1) / 2;
            if unsafe { self.rank(parent) } <= rank {
                break;
            }
            unsafe { self.shift(parent, spot) };
            spot = parent;
        }
        spot
    }

    /// # Safety
    /// `spot` is the hole below `len`, every other spot below `len` is a member.
    unsafe fn sink<'a>(&'a self, mut spot: u32, rank: Self::Rank<'a>) -> u32 {
        loop {
            if spot >= self.len() / 2 {
                return spot;
            }
            let mut child = spot * 2 + 1;
            if child + 1 < self.len() && unsafe { self.rank(child + 1) < self.rank(child) } {
                child += 1;
            }
            if rank <= unsafe { self.rank(child) } {
                return spot;
            }
            unsafe { self.shift(child, spot) };
            spot = child;
        }
    }

    /// # Safety
    /// `spot` is the hole below `len`, every other spot below `len` is a member.
    unsafe fn settle<'a>(&'a self, spot: u32, rank: Self::Rank<'a>) -> u32 {
        let up = unsafe { self.rise(spot, rank) };
        if up == spot {
            unsafe { self.sink(spot, rank) }
        } else {
            up
        }
    }
}
