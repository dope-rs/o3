pub mod raw;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<K> {
    OutOfRange { key: K, capacity: usize },
    Conflict { requested: K, current: K },
}
