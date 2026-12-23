/// the bytes from zero up to `below`, the one that `fold` brings right behind them, and the rest
pub(super) struct Bottom {
    pub(super) below: u32,
    pub(super) fold: u32,
    pub(super) left: u128,
}

impl Bottom {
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
    let bottom = Bottom::new(u32::MAX as u128 | 1 << b'"' | 1 << b'\\');
    assert!(bottom.below == 33 && bottom.fold == 2 && bottom.left == 1 << b'\\');
};
