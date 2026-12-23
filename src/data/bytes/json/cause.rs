#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    Byte,
    Number,
    Escape,
    Utf8,
    Depth,
    End,
}
