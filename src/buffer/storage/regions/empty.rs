pub trait Empty: Sized {
    const EMPTY: Self;
}

impl<O> Empty for Option<O> {
    const EMPTY: Self = None;
}
