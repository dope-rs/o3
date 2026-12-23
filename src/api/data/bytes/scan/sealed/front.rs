/// the bytes from zero up to `below`, the one that `fold` brings right behind them, and the rest
pub(super) struct Front {
    pub(super) below: u32,
    pub(super) fold: u32,
    pub(super) left: u128,
}

impl Front {
    pub(super) const fn new(out: u128) -> Self {
        let below = out.trailing_ones();
        let left = out & u128::MAX.unbounded_shl(below);
        let next = left.trailing_zeros();
        if left != 0 && below.is_power_of_two() && next < 2 * below {
            Self {
                below: below + 1,
                fold: next ^ below,
                left: left ^ 1 << next,
            }
        } else {
            Self {
                below,
                fold: 0,
                left,
            }
        }
    }
}

const _: () = {
    let front = Front::new(u32::MAX as u128 | 1 << b'"' | 1 << b'\\');
    assert!(front.below == 33 && front.fold == 2 && front.left == 1 << b'\\');
};
