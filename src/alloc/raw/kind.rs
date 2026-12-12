use crate::alloc::{self, plane};

pub trait Kind {
    type Item<E: alloc::raw::Shape>;
    type Axis;

    fn span<E: alloc::raw::Shape>(extent: &E) -> (usize, usize);
}

impl Kind for plane::Root {
    type Item<E: alloc::raw::Shape> = E::Root;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape>(extent: &E) -> (usize, usize) {
        (0, extent.len())
    }
}

impl Kind for plane::Tail {
    type Item<E: alloc::raw::Shape> = E::Tail;
    type Axis = plane::Tail;

    fn span<E: alloc::raw::Shape>(extent: &E) -> (usize, usize) {
        (extent.offset(), extent.tail_len())
    }
}

impl Kind for plane::Extra {
    type Item<E: alloc::raw::Shape> = E::Extra;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape>(extent: &E) -> (usize, usize) {
        (extent.extra(), extent.len())
    }
}

impl Kind for plane::Last {
    type Item<E: alloc::raw::Shape> = E::Last;
    type Axis = plane::Root;

    fn span<E: alloc::raw::Shape>(extent: &E) -> (usize, usize) {
        (extent.last(), extent.len())
    }
}
